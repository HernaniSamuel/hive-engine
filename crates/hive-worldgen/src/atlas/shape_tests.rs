//! Stages that shape the ground (ADR 0060), through the generator.

use std::collections::BTreeSet;
use std::sync::Barrier;
use std::thread;
use std::time::Duration;

use hive_world::{BlockId, ChunkBlocks, LocalPos, WorldPos};

use super::*;
use crate::biomes::{Biome, BiomeLayout, Biomes};
use crate::generator::{Generator, Land, WorldGenDef};
use crate::land::Ground;
use crate::land::tests::{LEVEL, blocks, chunk_ground, coasts, find, grounds, hills, of_hills};
use crate::stage::{Scripted, StageContext};
use crate::trees::{Crown, CrownShape, Tree, Trees};

type Made = Result<Option<Shape>, StageError>;
type ShapeFn = dyn Fn(&ShapeContext<'_>) -> Made + Send + Sync;

/// A stage that writes nothing and shapes the ground by a function.
struct Shaper {
    name: &'static str,
    /// The side of its map, whose regions say which they are.
    side: Option<u16>,
    limit: u16,
    shape: Box<ShapeFn>,
    /// The chunk columns it was called for, in order.
    asked: Arc<Mutex<Vec<[i64; 2]>>>,
}

impl Stage for Shaper {
    fn name(&self) -> &str {
        self.name
    }

    fn run(&self, _: &StageContext<'_>, _: &mut ChunkBlocks) -> Result<(), StageError> {
        Ok(())
    }

    fn map_side(&self) -> Option<u16> {
        self.side
    }

    fn map(&self, region: &MapContext<'_>) -> Result<Vec<u8>, StageError> {
        let [x, z] = region.position();
        if [x, z] == [9, 9] {
            return Err(region.error("no plan"));
        }
        Ok([x.to_le_bytes(), z.to_le_bytes()].concat())
    }

    fn shapes(&self) -> Option<u16> {
        Some(self.limit)
    }

    fn shape(&self, column: &ShapeContext<'_>) -> Made {
        self.asked.lock().unwrap().push(column.position());
        (self.shape)(column)
    }
}

fn shaper(limit: u16, shape: impl Fn(&ShapeContext<'_>) -> Made + Send + Sync + 'static) -> Shaper {
    Shaper {
        name: "test:shaper",
        side: None,
        limit,
        shape: Box::new(shape),
        asked: Arc::default(),
    }
}

/// A stage that asks what `ask` does of each chunk, after the trees.
fn asker(
    ask: impl Fn(&StageContext<'_>) -> Result<(), StageError> + Send + Sync + 'static,
) -> Box<dyn Stage> {
    Box::new(Scripted(
        "test:ask",
        move |context: &StageContext<'_>, _: &mut _| ask(context),
    ))
}

fn with(def: &WorldGenDef, stage: Shaper) -> Generator {
    Generator::with_game_stages(def, vec![Box::new(stage)], Vec::new())
}

fn pos(x: i64, y: i64, z: i64) -> ChunkPos {
    ChunkPos::new(x, y, z).expect("in range")
}

fn generate(generator: &Generator, at: ChunkPos) -> Result<ChunkBlocks, StageError> {
    let mut blocks = ChunkBlocks::new();
    generator.generate(at, &mut blocks).map(|()| blocks)
}

/// Each local column of a chunk, x fastest.
fn locals() -> impl Iterator<Item = (u8, u8)> + Clone {
    (0..32).flat_map(|z| (0..32).map(move |x| (x, z)))
}

/// A whole chunk column shaped by what `of` says of each of its block columns,
/// given its ground and its place in the world.
fn each(
    column: &ShapeContext<'_>,
    of: impl Fn(Ground, i64, i64) -> Option<(i64, Option<BlockId>)>,
) -> Shape {
    let [cx, cz] = column.position();
    let given = column.given();
    let mut shape = Shape::new();
    for (x, z) in locals() {
        let (world_x, world_z) = (cx * 32 + i64::from(x), cz * 32 + i64::from(z));
        if let Some((height, top)) = of(given.at(x, z), world_x, world_z) {
            shape.set(x, z, height, top);
        }
    }
    shape
}

/// The limit of the stage that [`carved`] describes.
const LIMIT: i64 = 16;

/// What a stage does to the block column `(x, z)` of the world: by how much it
/// moves the height, beyond its limit at times, and the top block it names.
/// Nothing in half of the columns.
fn carved(x: i64, z: i64) -> Option<(i64, Option<BlockId>)> {
    let [_, _, stone, snow, ..] = blocks();
    let draw = hive_noise::mix(x.cast_unsigned() ^ z.cast_unsigned().rotate_left(32));
    let by = (draw >> 8) % 41;
    let by = by.cast_signed() - 20;
    match draw % 8 {
        0 => Some((by, Some(stone))),
        1 => Some((0, Some(snow))),
        2 => Some((by, Some(BlockId::AIR))),
        3 => Some((by, None)),
        _ => None,
    }
}

/// The ground and the soil and rock under it where the land alone has `land`
/// and [`carved`] says `change`, written again from ADR 0060 and the
/// definitions of `land::tests`.
fn expected(def: &WorldGenDef, land: Ground, change: Option<(i64, Option<BlockId>)>) -> Expected {
    let [_, _, stone, snow, _, floor, beach] = blocks();
    let (by, named) = change.unwrap_or((0, None));
    let height = land.height + by.clamp(-LIMIT, LIMIT);
    let (surface, soil, water) = match &def.land {
        Land::Hills(terrain) => (terrain.surface, terrain.soil, None),
        Land::Biomes { biomes, .. } => {
            let biome = &biomes.as_slice()[land.biome.expect("biomes")];
            let (surface, soil) = if height < LEVEL {
                (floor, floor)
            } else if land.surface == beach && height <= LEVEL + 2 {
                (beach, beach)
            } else if biome.high.is_some() && height >= 110 {
                (snow, snow)
            } else {
                (biome.land.surface, biome.land.soil)
            };
            (surface, soil, (height < LEVEL).then_some(LEVEL))
        }
        Land::Empty => unreachable!("a land"),
    };
    Expected {
        ground: Ground {
            height,
            biome: land.biome,
            water,
            surface: named.unwrap_or(surface),
        },
        soil,
        rock: stone,
    }
}

#[derive(Clone)]
struct Expected {
    ground: Ground,
    soil: BlockId,
    rock: BlockId,
}

impl Expected {
    /// The block at the height `y`.
    fn block(&self, y: i64) -> BlockId {
        let [.., water, _, _] = blocks();
        let Ground {
            height, surface, ..
        } = self.ground;
        match height - y {
            0 => surface,
            1..=3 => self.soil,
            4.. => self.rock,
            _ if self.ground.water.is_some_and(|level| y <= level) => water,
            _ => BlockId::AIR,
        }
    }
}

/// That in the world of `def`, [`carved`], every block of the chunk columns
/// `columns` is the one that follows from the ground, and that every way to ask
/// tells that ground.
fn assert_carved(def: &WorldGenDef, columns: [[i64; 2]; 3]) {
    let land = Generator::new(def);
    let expected = columns.map(|chunk| {
        let [cx, cz] = chunk;
        let changes = locals().map(|(x, z)| carved(cx * 32 + i64::from(x), cz * 32 + i64::from(z)));
        let lands = grounds(&land, chunk).into_iter();
        lands
            .zip(changes)
            .map(|(land, change)| expected(def, land, change))
            .collect::<Vec<_>>()
    });
    let told = expected
        .clone()
        .map(|columns| columns.into_iter().map(|c| c.ground).collect::<Vec<_>>());
    let ask = move |context: &StageContext<'_>| {
        let view = context.land();
        for ([cx, cz], expected) in columns.iter().zip(&told) {
            let whole = chunk_ground(context, [*cx, *cz]);
            let taken = view.chunk_ground(*cx, *cz)?.expect("in the world");
            for ((x, z), ground) in locals().zip(expected) {
                let (world_x, world_z) = (cx * 32 + i64::from(x), cz * 32 + i64::from(z));
                assert_eq!(context.ground(world_x, world_z)?, Some(*ground));
                assert_eq!(view.ground(world_x, world_z)?, Some(*ground));
                assert_eq!((whole.at(x, z), taken.at(x, z)), (*ground, *ground));
            }
            let lowest = expected.iter().map(|ground| ground.height).min();
            assert_eq!(Some(whole.lowest()), lowest);
        }
        Ok(())
    };
    let stage = shaper(LIMIT as u16, |column| {
        let of = |ground: Ground, x, z| carved(x, z).map(|(by, top)| (ground.height + by, top));
        Ok(Some(each(column, of)))
    });
    let generator = Generator::with_game_stages(def, vec![Box::new(stage)], vec![asker(ask)]);
    // The first asks for columns that are not kept, the last for ones that are.
    for ([cx, cz], expected) in columns.iter().zip(&expected) {
        // From below the lowest rock to above the highest top.
        for cy in -3..7 {
            let at = pos(*cx, cy, *cz);
            let blocks = generate(&generator, at).expect("no stage fails");
            for (local, id) in blocks.blocks() {
                let column = &expected[usize::from(local.z()) * 32 + usize::from(local.x())];
                let y = at.block(local).y;
                assert_eq!(id, column.block(y), "{at:?} {local:?} {:?}", column.ground);
            }
        }
    }
}

#[test]
fn blocks_and_answers_are_those_of_the_shaped_hills() {
    assert_carved(&of_hills(), [[0, 0], [-3, 5], [-40, -1]]);
}

#[test]
fn blocks_and_answers_are_those_of_the_shaped_land_coast_and_sea() {
    let def = coasts();
    let land = Generator::new(&def);
    let [grass, _, stone, snow, _, floor, beach] = blocks();
    let has = |g: &[Ground], id| g.iter().any(|g| g.surface == id);
    let inland = find(&land, |g| {
        has(g, grass) && has(g, stone) && has(g, snow) && !has(g, beach) && !has(g, floor)
    });
    let coast = find(&land, |g| has(g, floor) && has(g, beach) && has(g, grass));
    let sea = find(&land, |g| g.iter().all(|g| g.height < LEVEL - 10));
    assert_carved(&def, [inland, coast, sea]);
}

/// A flat land at the height `base`, of one biome with trees or of hills.
fn flat(base: f32, trees: bool) -> WorldGenDef {
    let [grass, _, _, snow, water, ..] = blocks();
    let land = hills(base, 0.0);
    if !trees {
        let land = Land::Hills(land);
        return WorldGenDef { seed: 7, land };
    }
    let biomes = Biomes::new(vec![Biome {
        name: "test:flat".to_owned(),
        temperature: 0.5,
        humidity: 0.5,
        land,
        high: None,
    }]);
    // Of blocks that the land does not have.
    let tree = Tree {
        name: "test:tree".to_owned(),
        trunk: snow,
        height: [5, 9],
        crown: Some(Crown {
            leaves: water,
            shape: CrownShape::Ball {
                radius: RADIUS as u8,
            },
        }),
        spacing: 7,
        on: vec![grass],
        grows: vec![("test:flat".to_owned(), 30.0)],
    };
    WorldGenDef {
        seed: 7,
        land: Land::Biomes {
            layout: BiomeLayout {
                size: 256.0,
                blend: 0.1,
                trees: 1.0,
                sea: None,
            },
            trees: Trees::new(vec![tree], &biomes),
            biomes,
        },
    }
}

/// The radius of the crowns of [`flat`].
const RADIUS: i64 = 3;

/// Moves every block column by `by`.
fn lift(by: i64) -> impl Fn(&ShapeContext<'_>) -> Made {
    move |column| {
        let of = |ground: Ground, _, _| Some((ground.height + by, None));
        Ok(Some(each(column, of)))
    }
}

#[test]
fn a_land_moved_whole_is_that_of_the_other_height() {
    // 95 is the top of a chunk, and 40 blocks reach beyond the chunk above it
    // and into the one below its soil: where the land and the trees would not
    // look with the bounds of the land alone. A second stage, in the other
    // list, moves it as far again: beyond the bounds with the larger limit.
    for trees in [false, true] {
        for (by, twice) in [(40_i16, false), (-40, false), (40, true), (-40, true)] {
            let stage = |name| -> Box<dyn Stage> {
                Box::new(Shaper {
                    name,
                    ..shaper(40, lift(by.into()))
                })
            };
            let second = twice.then(|| stage("test:second"));
            let moved = Generator::with_game_stages(
                &flat(95.0, trees),
                vec![stage("test:first")],
                second.into_iter().collect(),
            );
            let whole = if twice { 2 * by } else { by };
            let other = Generator::new(&flat(95.0 + f32::from(whole), trees));
            let mut tops = BTreeSet::new();
            for cy in 0..6 {
                let at = pos(-1, cy, 2);
                let (moved, other) = (generate(&moved, at), generate(&other, at));
                assert!(moved == other, "{at:?} by {whole}, trees: {trees}");
                let blocks = other.expect("no stage fails");
                tops.extend(blocks.blocks().map(|(_, id)| id));
            }
            assert_eq!(tops.contains(&blocks()[4]), trees, "leaves");
        }
    }
}

#[test]
fn a_stage_shapes_what_the_one_before_it_left() {
    let [grass, _, stone, snow, ..] = blocks();
    // One is listed before the trees and the other after them.
    let first = Shaper {
        name: "test:first",
        ..shaper(3, move |column| {
            let given = column.given();
            assert!(locals().all(|(x, z)| given.at(x, z).height == 20));
            let mut shape = Shape::new();
            shape.set(0, 1, -500, Some(snow));
            // The last one counts.
            shape.set(0, 1, 23, Some(stone));
            shape.set(31, 1, 23, Some(stone));
            Ok(Some(shape))
        })
    };
    let second = Shaper {
        name: "test:second",
        ..shaper(5, move |column| {
            // By both doors, and the same twice.
            for given in [column.given(), column.land().given(), column.given()] {
                let at = |x| (given.at(x, 1).height, given.at(x, 1).surface);
                assert_eq!(
                    (at(0), at(31), at(2)),
                    ((23, stone), (23, stone), (20, grass))
                );
            }
            let mut shape = Shape::new();
            // The land's block takes the other away, and the limit counts from
            // the height given.
            shape.set(31, 1, 90, None);
            shape.set(2, 1, 18, Some(snow));
            Ok(Some(shape))
        })
    };
    let ask = move |context: &StageContext<'_>| {
        let ground = chunk_ground(context, [4, -7]);
        for (x, z) in locals() {
            let expected = match (x, z) {
                (0, 1) => (23, stone),
                (31, 1) => (28, grass),
                (2, 1) => (18, snow),
                _ => (20, grass),
            };
            let ground = ground.at(x, z);
            assert_eq!((ground.height, ground.surface), expected, "{x} {z}");
        }
        Ok(())
    };
    // The first stage to run is told what the last one shapes.
    let generator = Generator::with_game_stages(
        &flat(20.0, false),
        vec![asker(ask), Box::new(first)],
        vec![Box::new(second)],
    );
    let blocks = generate(&generator, pos(4, 0, -7)).expect("no stage fails");
    let block = |x, y| blocks.get(LocalPos::new(x, y, 1).expect("local"));
    assert_eq!([block(0, 23), block(0, 24)], [stone, BlockId::AIR]);
    assert_eq!([block(31, 28), block(31, 29)], [grass, BlockId::AIR]);
    assert_eq!([block(2, 18), block(2, 19)], [snow, BlockId::AIR]);
}

#[test]
fn a_height_is_brought_to_within_the_limit() {
    for limit in [0_u16, 1, 256] {
        let by = i64::from(limit);
        let asked = [
            i64::MIN,
            20 - by - 1,
            20 - by,
            20,
            20 + by,
            20 + by + 1,
            i64::MAX,
        ];
        let expected = [20 - by, 20 - by, 20 - by, 20, 20 + by, 20 + by, 20 + by];
        let stage = shaper(limit, move |_| {
            let mut shape = Shape::new();
            for (x, height) in (0..).zip(asked) {
                shape.set(x, 0, height, None);
            }
            Ok(Some(shape))
        });
        let ask = move |context: &StageContext<'_>| {
            for (x, height) in (0..).zip(expected) {
                let ground = context.ground(x, 0)?.expect("hills");
                assert_eq!(ground.height, height, "{x} of {limit}");
            }
            Ok(())
        };
        let stages: Vec<Box<dyn Stage>> = vec![Box::new(stage), asker(ask)];
        let generator = Generator::with_game_stages(&flat(20.0, false), stages, Vec::new());
        generate(&generator, pos(0, 0, 0)).expect("no stage fails");
    }
    let built = std::panic::catch_unwind(|| with(&of_hills(), shaper(257, |_| Ok(None))));
    let why = built.err().expect("refused");
    let why = why.downcast::<String>().expect("a message");
    assert!(why.contains("\"test:shaper\" moves the ground by"), "{why}");
}

#[test]
#[should_panic(expected = "(32, 0) is not in a chunk")]
fn a_shape_has_no_column_outside_the_chunk() {
    Shape::new().set(32, 0, 5, None);
}

#[test]
fn a_beach_is_one_at_its_heights_alone_and_dug_land_is_the_sea_s_bed() {
    let def = coasts();
    let [grass, _, stone, _, water, floor, beach] = blocks();
    let plain = Generator::new(&def);
    let chunk = find(&plain, |g| {
        let count = |id| g.iter().filter(|g| g.surface == id).count();
        count(beach) > 50 && count(floor) > 50 && count(grass) + count(stone) > 50
    });
    let lands = grounds(&plain, chunk);
    // What each column is moved to, by its place.
    let target = |x: u8, z: u8| [LEVEL + 10, LEVEL - 1, LEVEL + 2][usize::from((x + z) % 3)];
    let stage = shaper(256, move |column| {
        let mut shape = Shape::new();
        for (x, z) in locals() {
            shape.set(x, z, target(x, z), None);
        }
        // It changes none but this one.
        Ok((column.position() == chunk).then_some(shape))
    });
    let told = Arc::new(Mutex::new(Vec::new()));
    let slot = Arc::clone(&told);
    let ask = move |context: &StageContext<'_>| {
        let ground = chunk_ground(context, chunk);
        *slot.lock().unwrap() = locals().map(|(x, z)| ground.at(x, z)).collect();
        Ok(())
    };
    let generator = Generator::with_game_stages(&def, vec![Box::new(stage), asker(ask)], vec![]);
    let [cx, cz] = chunk;
    // The chunk of the level, which has every height moved to and the block
    // under it.
    let blocks = generate(&generator, pos(cx, LEVEL.div_euclid(32), cz)).expect("no stage fails");
    let mut seen = BTreeSet::new();
    for ((x, z), (land, ground)) in locals().zip(lands.iter().zip(&*told.lock().unwrap())) {
        let block = |y: i64| {
            let y = y.rem_euclid(32) as u8;
            blocks.get(LocalPos::new(x, y, z).expect("local"))
        };
        let height = target(x, z);
        assert_eq!(ground.height, height);
        assert_eq!(block(height), ground.surface);
        if height < LEVEL {
            // Under water, whatever it was.
            assert_eq!((ground.surface, ground.water), (floor, Some(LEVEL)));
            assert_eq!(
                [block(height - 1), block(LEVEL), block(LEVEL + 1)],
                [floor, water, BlockId::AIR]
            );
        } else {
            let stays = land.surface == beach && height == LEVEL + 2;
            assert_eq!(ground.surface == beach, stays, "{land:?} at {height}");
            assert!(ground.surface != floor && ground.water.is_none());
            assert_eq!(block(height + 1), BlockId::AIR);
        }
        seen.insert((land.surface == beach, land.surface == floor, height));
    }
    assert_eq!(seen.len(), 9, "{seen:?}");
}

#[test]
fn a_land_put_back_by_the_next_stage_is_the_land_again() {
    let def = coasts();
    let plain = Generator::new(&def);
    let [.., beach] = blocks();
    let chunk = find(&plain, |g| g.iter().any(|g| g.surface == beach));
    let lands = grounds(&plain, chunk);
    let back = Shaper {
        name: "test:back",
        ..shaper(10, move |column| {
            let given = column.given();
            assert!(locals().all(|(x, z)| given.at(x, z).surface != beach));
            lift(-10)(column)
        })
    };
    let ask = move |context: &StageContext<'_>| {
        let ground = chunk_ground(context, chunk);
        for ((x, z), land) in locals().zip(&lands) {
            assert_eq!(ground.at(x, z), *land, "{x} {z}");
        }
        Ok(())
    };
    let stages: Vec<Box<dyn Stage>> =
        vec![Box::new(shaper(10, lift(10))), Box::new(back), asker(ask)];
    let generator = Generator::with_game_stages(&def, stages, Vec::new());
    let at = pos(chunk[0], 2, chunk[1]);
    assert!(generate(&generator, at) == generate(&plain, at));
}

#[test]
fn eight_threads_shape_a_column_once() {
    const THREADS: i64 = 8;
    let stage = shaper(4, |column| {
        // Long enough for the others to come and find it being shaped.
        thread::sleep(Duration::from_millis(50));
        lift(4)(column)
    });
    let asked = Arc::clone(&stage.asked);
    let generator = with(&of_hills(), stage);
    let start = Barrier::new(THREADS as usize);
    thread::scope(|scope| {
        for y in 0..THREADS {
            let (generator, start) = (&generator, &start);
            scope.spawn(move || {
                start.wait();
                generate(generator, pos(3, y - 2, -5)).expect("no stage fails");
            });
        }
    });
    assert_eq!(*asked.lock().unwrap(), [[3, -5]]);
}

#[test]
fn a_far_column_is_shaped_once_and_enters_no_store_of_the_land() {
    let stage = shaper(4, lift(4));
    let asked = Arc::clone(&stage.asked);
    let ask = |context: &StageContext<'_>| {
        for _ in 0..2 {
            context.ground(5000, -5000)?.expect("a land");
            chunk_ground(context, [-700, 9]).lowest();
        }
        Ok(())
    };
    let stages: Vec<Box<dyn Stage>> = vec![Box::new(stage), asker(ask)];
    let generator = Generator::with_game_stages(&flat(40.0, true), stages, Vec::new());
    // High above the land, whose own stage and trees then ask for nothing.
    generate(&generator, pos(-2, 50, 3)).expect("no stage fails");
    let far = [[156, -157], [-700, 9]];
    assert_eq!(*asked.lock().unwrap(), [&[[-2, 3]], &far[..]].concat());
    assert_eq!((generator.kept_columns(), generator.kept_shapes()), (0, 3));

    // On the ground the trees ask as far as two chunk columns away.
    for cy in 0..3 {
        generate(&generator, pos(-2, cy, 3)).expect("no stage fails");
    }
    assert_eq!(generator.kept_columns(), 1, "the chunk's own");
    let asked = asked.lock().unwrap();
    let once: BTreeSet<_> = asked.iter().copied().collect();
    assert_eq!(once.len(), asked.len());
    let around = (-4..=0).flat_map(|x| (1..=5).map(move |z| [x, z]));
    assert_eq!(once, around.chain(far).collect());
}

#[test]
fn shapes_are_thrown_away_and_come_out_again() {
    let stage = shaper(4, lift(-4));
    let asked = Arc::clone(&stage.asked);
    let ask = |context: &StageContext<'_>| {
        // Those of the chunk and of 2048 others: the first leaves.
        if context.position().y() == 40 {
            for cx in 1..=2048 {
                context.ground(cx * 32, 0)?;
            }
        }
        Ok(())
    };
    let stages: Vec<Box<dyn Stage>> = vec![Box::new(stage), asker(ask)];
    let generator = Generator::with_game_stages(&of_hills(), stages, Vec::new());
    let first = generate(&generator, pos(0, 0, 0));
    assert_eq!(generator.kept_shapes(), 1);
    generator.forget_columns();
    assert_eq!((generator.kept_shapes(), generator.kept_columns()), (0, 0));
    assert!(generate(&generator, pos(0, 0, 0)) == first);
    assert_eq!(*asked.lock().unwrap(), [[0, 0]; 2]);

    generate(&generator, pos(0, 40, 0)).expect("no stage fails");
    assert_eq!(generator.kept_shapes(), 2048);
    generate(&generator, pos(0, 41, 0)).expect("no stage fails");
    let asked = asked.lock().unwrap();
    assert_eq!(asked.len(), 2 + 2048 + 1);
    assert_eq!(asked.last(), Some(&[0, 0]));
}

#[test]
fn a_stage_that_shapes_reads_its_map() {
    let region = |x: i64, z: i64| [x.to_le_bytes(), z.to_le_bytes()].concat();
    let stage = Shaper {
        side: Some(16),
        ..shaper(1, move |column| {
            let [x, z] = column.position().map(|c| c.div_euclid(16));
            for (dx, dz) in [(0, 0), (-1, 2)] {
                let expected = region(x + i64::from(dx), z + i64::from(dz));
                assert_eq!(column.map(dx, dz)?.as_deref(), Some(&*expected));
                assert_eq!(column.land().map(dx, dz)?.as_deref(), Some(&*expected));
            }
            assert_eq!(
                column.stage_seed(),
                hive_noise::named_seed(7, "test:shaper")
            );
            Ok(None)
        })
    };
    let asked = Arc::clone(&stage.asked);
    let without = Shaper {
        name: "test:none",
        ..shaper(1, |column| {
            assert_eq!(column.map(0, 0)?, None);
            Ok(None)
        })
    };
    let stages: Vec<Box<dyn Stage>> = vec![Box::new(stage), Box::new(without)];
    let generator = Generator::with_game_stages(&of_hills(), stages, Vec::new());
    generate(&generator, pos(-1, 0, 33)).expect("no stage fails");
    assert_eq!(asked.lock().unwrap().len(), 1);
    // A region that fails does so before the stage is called.
    let error = generate(&generator, pos(9 * 16, 0, 9 * 16)).expect_err("no region");
    assert_eq!(error.why, "no plan");
    assert_eq!(asked.lock().unwrap().len(), 1);
}

#[test]
fn an_error_reaches_every_chunk_that_needs_the_ground() {
    let fails = || {
        shaper(4, |column| {
            if column.position() == [5, 0] {
                return Err(column.error("too steep"));
            }
            Ok(None)
        })
    };
    let expected = StageError {
        stage: "test:shaper".to_owned(),
        why: "too steep".to_owned(),
    };
    // One stage asks for a block column of it, and another for all.
    let ask = |context: &StageContext<'_>| match context.position().z() {
        7 => context.ground(5 * 32, 0).map(|_| ()),
        8 => context.land().chunk_ground(5, 0).map(|_| ()),
        _ => Ok(()),
    };
    let stage = fails();
    let asked = Arc::clone(&stage.asked);
    let stages: Vec<Box<dyn Stage>> = vec![Box::new(stage), asker(ask)];
    let generator = Generator::with_game_stages(&flat(20.0, true), stages, Vec::new());
    // Its own, one high in the sky, those two, and two whose trees ask.
    for at in [
        pos(5, 0, 0),
        pos(5, 900, 0),
        pos(40, 50, 7),
        pos(40, 50, 8),
        pos(3, 0, 0),
        pos(6, 0, -2),
    ] {
        let error = generate(&generator, at).err();
        assert_eq!(error.as_ref(), Some(&expected), "{at:?}");
    }
    // And no other, such as one whose trees would ask but are far below.
    for at in [pos(2, 0, 0), pos(3, 50, 0), pos(40, 0, 9)] {
        generate(&generator, at).expect("another column");
    }
    let asked = asked.lock().unwrap();
    let times = asked.iter().filter(|at| **at == [5, 0]).count();
    assert_eq!(times, 1, "the error is kept as a shape is");
}

/// The blocks of the chunks of 6×6 columns from the origin, three tall.
struct Area(Vec<ChunkBlocks>);

impl Area {
    const SIDE: i64 = 6 * 32;
    const TALL: i64 = 3 * 32;

    fn of(generator: &Generator) -> Self {
        let places = (0..6).flat_map(|x| (0..3).flat_map(move |y| (0..6).map(move |z| (x, y, z))));
        let chunks = places.map(|(x, y, z)| generate(generator, pos(x, y, z)));
        Self(
            chunks
                .map(|blocks| blocks.expect("no stage fails"))
                .collect(),
        )
    }

    fn block(&self, x: i64, y: i64, z: i64) -> BlockId {
        let block = WorldPos::new(x, y, z);
        let at = block.chunk();
        self.0[((at.x() * 3 + at.y()) * 6 + at.z()) as usize].get(block.local())
    }

    /// The top block of each trunk's column under it and the trunk's height, for
    /// the trees whose crown is in the area.
    fn trunks(&self) -> Vec<([i64; 3], i64)> {
        let [_, _, _, trunk, ..] = blocks();
        let inside = RADIUS..Self::SIDE - RADIUS;
        let mut trunks = Vec::new();
        for x in inside.clone() {
            for z in inside.clone() {
                let is = |y| self.block(x, y, z) == trunk;
                if let Some(first) = (1..Self::TALL).find(|&y| is(y)) {
                    let height = (first..Self::TALL).take_while(|&y| is(y)).count() as i64;
                    trunks.push(([x, first - 1, z], height));
                }
            }
        }
        trunks
    }
}

#[test]
fn no_tree_grows_on_a_top_block_that_is_not_its_own() {
    let [grass, _, stone, ..] = blocks();
    // Roads five blocks wide, as high as the land.
    let paved = |x: i64| x.rem_euclid(16) < 5;
    let stage = shaper(0, move |column| {
        let of = |ground: Ground, x, _| paved(x).then_some((ground.height, Some(stone)));
        Ok(Some(each(column, of)))
    });
    let plain = Area::of(&Generator::new(&flat(40.0, true)));
    let roads = Area::of(&with(&flat(40.0, true), stage));
    let trees = roads.trunks();
    for &([x, y, z], _) in &trees {
        assert!(!paved(x), "{x} {z}");
        assert_eq!((y, roads.block(x, y, z)), (40, grass));
    }
    let on_roads = plain.trunks();
    let on_roads = on_roads.iter().filter(|([x, ..], _)| paved(*x)).count();
    assert!(
        on_roads > 20 && trees.len() > 50,
        "{on_roads} {}",
        trees.len()
    );
}

#[test]
fn a_tree_is_whole_across_the_border_of_a_shaped_column() {
    let [_, _, _, trunk, leaves, ..] = blocks();
    // Every other chunk column along x is higher.
    let raised = |x: i64| x.div_euclid(32) % 2 == 1;
    let stage = shaper(6, move |column| {
        let of = |ground: Ground, _, _| Some((ground.height + 6, None));
        Ok((column.position()[0] % 2 == 1).then(|| each(column, of)))
    });
    let area = Area::of(&with(&flat(40.0, true), stage));
    let ground = |x| if raised(x) { 46 } else { 40 };
    let mut across = [0, 0];
    for ([x, y, z], height) in area.trunks() {
        assert_eq!(y, ground(x));
        // The layers of a ball (ADR 0052) around the top of the trunk.
        for dx in -RADIUS..=RADIUS {
            for dz in -RADIUS..=RADIUS {
                for up in -RADIUS..=RADIUS {
                    let at = [x + dx, y + height + up, z + dz];
                    let far = dx * dx + dz * dz + up * up;
                    if far > RADIUS * RADIUS + RADIUS / 2 || at[1] <= ground(at[0]) {
                        continue;
                    }
                    let found = area.block(at[0], at[1], at[2]);
                    assert!(found == leaves || found == trunk, "{found:?} at {at:?}");
                    if raised(x) != raised(at[0]) {
                        across[usize::from(raised(x))] += 1;
                    }
                }
            }
        }
    }
    assert!(across.iter().all(|&blocks| blocks > 50), "{across:?}");
}

#[test]
fn a_world_without_a_land_has_no_ground_to_shape() {
    let stage = shaper(4, |_| unreachable!("there is no ground"));
    let asked = Arc::clone(&stage.asked);
    let ask = |context: &StageContext<'_>| {
        assert_eq!(context.ground(0, 0)?, None);
        assert!(context.chunk_ground(0, 0)?.is_none());
        Ok(())
    };
    let generator = Generator::with_stages(7, vec![Box::new(stage), asker(ask)]);
    generate(&generator, pos(0, 0, 0)).expect("no stage fails");
    assert!(asked.lock().unwrap().is_empty());
    assert_eq!(generator.kept_shapes(), 0);
}

#[test]
fn the_corners_of_the_world_are_shaped() {
    let plain = Generator::new(&of_hills());
    let corners = [(ChunkPos::MIN, i64::MIN), (ChunkPos::MAX, i64::MAX)];
    let expected = corners.map(|(_, x)| plain.ground(x, x).expect("hills").height + 4);
    let ask = move |context: &StageContext<'_>| {
        for ((chunk, x), height) in corners.into_iter().zip(expected) {
            assert_eq!(context.ground(x, x)?.expect("hills").height, height);
            let local = WorldPos::new(x, 0, x).local();
            let ground = chunk_ground(context, [chunk; 2]).at(local.x(), local.z());
            assert_eq!(ground.height, height);
            // Beyond it there is nothing to shape.
            let beyond = chunk + chunk.signum();
            assert!(context.chunk_ground(beyond, chunk)?.is_none());
        }
        Ok(())
    };
    let stages: Vec<Box<dyn Stage>> = vec![Box::new(shaper(4, lift(4))), asker(ask)];
    let generator = Generator::with_game_stages(&of_hills(), stages, Vec::new());
    for (chunk, _) in corners {
        generate(&generator, pos(chunk, 0, chunk)).expect("no stage fails");
    }
    assert_eq!(generator.kept_shapes(), 2);
}
