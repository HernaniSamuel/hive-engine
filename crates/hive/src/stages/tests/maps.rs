//! Maps and shaped ground of a linked game (ADRs 0059 and 0060): what its code
//! is given and what the engine makes of its answers, for the fixture's trench
//! and for closures. What the land does with a shape is tested in
//! `hive-worldgen`.

use super::*;
use crate::module_game::tests::{fixture, options};

/// The stages of `hive-api`'s fixture, linked, with its trench alone, whose floor
/// is of [`BRICK`].
fn trench() -> (Vec<StageDef>, Box<dyn Stages>) {
    // As many blocks as `registry` has, with the same ids.
    let mut game = fixture::create(&options(&[
        (
            "blocks",
            "fixture:grass,fixture:stone,fixture:wood,fixture:brick",
        ),
        ("trench", "1"),
        ("trench_block", "fixture:brick"),
    ]));
    let mut setup = Setup::new(TickRate::DEFAULT);
    game.init(&mut setup).expect("it declares well");
    let declared = setup.into_declarations();
    assert_eq!(declared.blocks.len(), NAMES.len());
    (declared.stages, game.stages().expect("it declared one"))
}

fn stages_of(declared: Vec<StageDef>, code: impl Into<StageCode>) -> WorldStages {
    WorldStages::new(declared, code.into(), 5, &Jobs::inline())
}

/// The hills `land` with `stages`.
fn hills(land: TerrainDef, stages: Vec<StageUse>) -> crate::WorldGenDef {
    crate::WorldGenDef {
        land: crate::Land::Hills(land),
        ..empty(stages)
    }
}

/// The stage `name` with a map and a say in the ground.
fn shaping(name: &str, map: Option<u16>, ground: Option<u16>) -> StageDef {
    StageDef {
        map,
        ground,
        ..declared(name)
    }
}

/// Every block column of a chunk, x then z.
fn columns() -> impl Iterator<Item = (u8, u8)> {
    (0..32).flat_map(|z| (0..32).map(move |x| (x, z)))
}

/// The heights of the blocks of one column of chunks: what is at a height, in
/// the chunks of y -1 and 0.
struct Tower([ChunkBlocks; 2]);

impl Tower {
    fn new(generator: &Generator, [cx, cz]: [i64; 2]) -> Self {
        Self([-1, 0].map(|y| made(generator, chunk(cx, y, cz)).expect("made")))
    }

    /// The highest block that is not air at local `(x, z)`, and which it is.
    fn top(&self, x: u8, z: u8) -> (i64, hive_api::BlockId) {
        let at = |y: i64| {
            let local = LocalPos::new(x, y.rem_euclid(32) as u8, z).expect("in a chunk");
            convert::api_block(self.0[(y.div_euclid(32) + 1) as usize].get(local))
        };
        let top = (-32..32).rev().find(|&y| at(y) != AIR);
        top.map(|y| (y, at(y))).expect("some ground")
    }
}

#[test]
fn the_trench_goes_where_the_land_of_its_region_is_lowest() {
    let (declared, code) = trench();
    let stages = stages_of(declared, code);
    // Heights from -10 to 30.
    let land = TerrainDef {
        amplitude: 20.0,
        wavelength: 200.0,
        octaves: 2,
        ..flat()
    };
    let generator = terrain(
        &stages,
        &hills(land, vec![used(0, Place::BeforeTrees, 6.0)]),
    );
    let generator = generator.generator();
    let land = |x, z| generator.ground(x, z).expect("a land").height;
    // The last chunk column of a region and the first of the one to the east,
    // over the 512 blocks of their sides.
    for cx in [-1_i64, 0] {
        let west = cx.div_euclid(16) * 512;
        let sums: Vec<i64> = (0..64)
            .map(|row| (0..64).map(|x| land(west + 8 * x, 8 * row)).sum())
            .collect();
        let lowest = sums.iter().min().expect("64 rows");
        assert!(sums.iter().filter(|&sum| sum == lowest).count() == 1);
        let row = sums.iter().position(|sum| sum == lowest).expect("one") as i64;
        for cz in 0..16 {
            let tower = Tower::new(&generator, [cx, cz]);
            for (x, z) in columns() {
                let (bx, bz) = (cx * 32 + i64::from(x), cz * 32 + i64::from(z));
                let expected = if bz.div_euclid(8) == row {
                    (land(bx, bz) - 6, BRICK)
                } else {
                    (land(bx, bz), GRASS)
                };
                assert_eq!(tower.top(x, z), expected, "({bx}, {bz})");
            }
        }
    }
}

#[test]
fn threads_and_the_order_of_the_chunks_do_not_change_a_shaped_world() {
    let (declared, code) = trench();
    let stages = stages_of(declared, code);
    // Trees too, which ask for the ground of the chunks around.
    let terrain = terrain(&stages, &woods(vec![used(0, Place::BeforeTrees, 6.0)]));
    // The whole width of two regions, which share a border, where they meet.
    let chunks: Vec<ChunkPos> = (0..2 * 2 * 16)
        .map(|i| chunk(i % 2 - 1, i / 2 % 2, i / 4))
        .collect();
    let forward: Vec<usize> = (0..chunks.len()).collect();
    let mixed: Vec<usize> = forward.iter().map(|i| (i * 37 + 11) % 64).collect();
    let one = made_by(1, &terrain, &chunks, &forward);
    for (threads, order) in [(1, &mixed), (8, &forward), (8, &mixed)] {
        let other = made_by(threads, &terrain, &chunks, order);
        assert!(one == other, "{threads} threads");
    }

    let count = |block: hive_api::BlockId| {
        let of = |blocks: &ChunkBlocks| {
            let blocks = blocks.blocks();
            blocks.filter(|(_, id)| id.index() == block.index()).count()
        };
        one.iter().map(|(_, blocks)| of(blocks)).sum::<usize>()
    };
    // Each trench is 8 blocks wide, over 32 of its length here.
    assert_eq!(count(BRICK), 2 * 8 * 32);
    assert!(count(WOOD) > 0, "there are trees");
    // Trees do not grow on bricks.
    for (index, blocks) in &one {
        let bricks = blocks
            .blocks()
            .filter(|(_, id)| id.index() == BRICK.index());
        for (at, _) in bricks {
            assert_eq!(chunks[*index].y(), 0);
            assert_eq!(at.y(), 4);
            let above = LocalPos::new(at.x(), 5, at.z()).expect("in a chunk");
            assert_eq!(convert::api_block(blocks.get(above)), AIR);
        }
    }
}

#[test]
fn each_block_column_gets_what_was_set_for_it() {
    let surface = |z: u8| [None, Some(AIR), Some(BRICK)][usize::from(z % 3)];
    let code = Code::new(|_, _, chunk| {
        // The stage that runs is told what it shaped.
        let ground = chunk.ground(33, 2).expect("a land");
        assert_eq!((ground.height, ground.surface), (12, BRICK));
    })
    .forming(move |_, _, column| {
        assert_eq!(column.position(), [1, 0]);
        assert_eq!(column.map(0, 0), None, "it declared no map");
        for (x, z) in columns().filter(|&(x, _)| x < 16) {
            let given = column.given(x, z);
            assert_eq!((given.height, given.surface), (10, GRASS));
            column.set(x, z, given.height + i64::from(x) + 1, surface(z));
        }
    });
    let stages = stages_of(vec![shaping("test:steps", None, Some(5))], code);
    let def = hills(flat(), vec![used(0, Place::AfterTrees, 0.0)]);
    let generator = terrain(&stages, &def).generator();
    let tower = Tower::new(&generator, [1, 0]);
    for (x, z) in columns() {
        // No more than five blocks up.
        let height = 10 + i64::from(x + 1).min(5);
        let expected = match surface(z) {
            _ if x >= 16 => (10, GRASS),
            None => (height, GRASS),
            // The soil under it is the land's.
            Some(AIR) => (height - 1, GRASS),
            Some(block) => (height, block),
        };
        assert_eq!(tower.top(x, z), expected, "({x}, {z})");
    }
}

#[test]
fn the_largest_map_and_limit_that_a_setup_takes_make_a_generator() {
    let code = Code::new(|_, _, _| {})
        .planning(|_, _, region| {
            assert_eq!(region.side(), 256 * 32);
            vec![1]
        })
        .forming(|_, _, column| {
            assert_eq!(column.map(0, 0), Some(vec![1]));
            column.set(0, 0, i64::MIN, Some(BRICK));
        });
    let def = shaping("test:large", Some(256), Some(256));
    Setup::new(TickRate::DEFAULT)
        .stage(def.clone())
        .expect("not refused");
    let stages = stages_of(vec![def], code);
    let def = hills(flat(), vec![used(0, Place::AfterTrees, 0.0)]);
    let blocks = made(&terrain(&stages, &def).generator(), chunk(0, -8, 0)).expect("made");
    // The ground is at 10 - 256, the tenth block of the chunk under it.
    let at = |y| blocks.get(LocalPos::new(0, y, 0).expect("in a chunk"));
    assert_eq!([at(10), at(11)].map(convert::api_block), [BRICK, AIR]);
}

/// The height that [`asking`]'s second stage gives the chunk column of x `cx`.
fn lifted(cx: i64) -> i64 {
    10 + (cx.div_euclid(2) + 1).rem_euclid(5)
}

/// Two stages: `test:asks`, which has a map and runs `asks`, and
/// `test:lifts`, which lifts each chunk column by what the region to the
/// east of its own says.
fn asking(
    asks: impl Fn(&StageWorld, StageId, &mut StageChunk<'_>) + Send + Sync + 'static,
) -> Code {
    Code::new(move |world, stage, chunk| {
        if stage.index() == 0 {
            asks(world, stage, chunk);
        }
    })
    .planning(|_, stage, region| {
        let [x, z] = region.position();
        if stage.index() == 0 {
            vec![x as u8, z as u8]
        } else {
            vec![x.rem_euclid(5) as u8]
        }
    })
    .forming(|_, stage, column| {
        assert_eq!(stage.index(), 1);
        let up = column.map(1, 0).expect("it has a map")[0];
        for (x, z) in columns() {
            let height = column.given(x, z).height + i64::from(up);
            column.set(x, z, height, Some(BRICK));
        }
    })
}

fn asking_stages() -> Vec<StageDef> {
    vec![
        shaping("test:asks", Some(4), None),
        shaping("test:lifts", Some(2), Some(5)),
    ]
}

fn both_used() -> Vec<StageUse> {
    // The one that lifts runs later: the land has its shape all the same.
    vec![
        used(0, Place::BeforeTrees, 0.0),
        used(1, Place::AfterTrees, 0.0),
    ]
}

#[test]
fn a_stage_is_told_the_far_ground_that_another_shapes_and_its_far_regions() {
    let code = asking(|_, _, chunk| {
        let [cx, cz] = [chunk.position().x(), chunk.position().z()];
        let height = |ground: Option<Ground>| {
            let ground = ground.expect("a land");
            assert_eq!(ground.surface, BRICK);
            ground.height
        };
        // Its own column, and ones no chunk was made of.
        let near = chunk.ground(cx * 32 + 3, cz * 32);
        assert_eq!(height(near), lifted(cx));
        for far in [cx + 156, cx - 91] {
            assert_eq!(height(chunk.ground(far * 32 + 8, 3)), lifted(far));
            let ground = chunk.chunk_ground(far, cz + 40).expect("in the world");
            assert_eq!(height(Some(ground.at(31, 9))), lifted(far));
        }
        for (dx, dz) in [(0, 0), (3, -2), (-7, 0)] {
            let [x, z] = [(cx, dx), (cz, dz)].map(|(c, d)| c.div_euclid(4) + i64::from(d));
            assert_eq!(chunk.map(dx, dz), Some(vec![x as u8, z as u8]));
        }
        chunk.set(local(0, 31, 0), STONE);
    });
    let starts = Arc::clone(&code.starts);
    let stages = stages_of(asking_stages(), code);
    let generator = terrain(&stages, &woods(both_used())).generator();
    for cx in [0, 9] {
        let blocks = made(&generator, chunk(cx, 0, -5)).expect("made");
        let at = |x, y| {
            let local = LocalPos::new(x, y, 0).expect("in a chunk");
            convert::api_block(blocks.get(local))
        };
        assert_eq!(at(0, 31), STONE, "it went through its questions");
        assert_eq!(at(3, lifted(cx) as u8), BRICK);
        // A copy that runs, one that shapes inside its question, and one that
        // plans inside that one's. All three stay for the next chunk.
        assert_eq!(starts.lock().unwrap().len(), 3);
    }
}

/// A game of the stages of [`asking_stages`] over its woods, whose code is
/// [`failing_far`].
#[derive(Debug)]
struct FailsFar;

/// [`asking`], with a second stage that fails on the chunk columns far to the
/// east, for which the first asks with `question`.
fn failing_far(question: fn(&StageChunk<'_>) -> bool) -> Code {
    asking(move |_, _, chunk| {
        // What it does of the `None` is wrong too, and not what is reported.
        if !question(chunk) {
            chunk.fill(UNKNOWN);
        }
    })
    .forming(|_, _, column| {
        if column.position()[0] > 50 {
            column.set(3, 3, 0, Some(UNKNOWN));
        }
    })
}

impl Game for FailsFar {
    fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
        for name in NAMES {
            setup.block(&crate::BlockDef::new(name))?;
        }
        for stage in asking_stages() {
            setup.stage(stage)?;
        }
        Ok(())
    }

    fn tick(&mut self, _: &TickInput, world: &mut World) {
        let def = hills(flat(), both_used());
        world.stream(&def, &AREA).expect("valid");
    }

    fn present(&self, _: &PresentInput, _: &mut Frame) {}

    fn stages(&self) -> Option<Box<dyn Stages>> {
        let code = failing_far(|chunk| chunk.ground(5000, 0).is_some());
        Some(Box::new(code))
    }
}

#[test]
fn a_stage_that_fails_inside_the_question_of_another_pauses_the_game_with_its_name() {
    for jobs in [Jobs::inline(), Jobs::new()] {
        let mut runner = Runner::with_jobs(FailsFar, TickRate::DEFAULT, jobs).unwrap();
        runner.step();
        runner.finish_loading();
        let GameFault::Stage { stage, why } = runner.fault().expect("paused") else {
            panic!("a stage: {:?}", runner.fault());
        };
        assert_eq!(stage, "test:lifts");
        assert!(why.contains("block id 5"), "{why}");
        let tick = runner.tick();
        runner.step();
        assert_eq!(runner.tick(), tick);
    }
}

#[test]
fn the_error_inside_a_question_is_that_of_the_chunk() {
    let questions: [fn(&StageChunk<'_>) -> bool; 2] = [
        |chunk| chunk.ground(5000, 0).is_some(),
        |chunk| chunk.chunk_ground(100, 0).is_some(),
    ];
    for question in questions {
        let code = failing_far(question);
        let starts = Arc::clone(&code.starts);
        let stages = stages_of(asking_stages(), code);
        let generator = terrain(&stages, &hills(flat(), both_used())).generator();
        let error = made(&generator, chunk(0, 0, 0)).expect_err("the far column fails");
        assert_eq!(error.stage, "test:lifts");
        assert!(error.why.contains("block id 5"), "{error}");
        // Neither the copy that failed nor the one that was told `None` is used
        // again.
        let before = starts.lock().unwrap().len();
        assert_eq!(before, 2);
        made(&generator, chunk(0, 0, 0)).expect_err("still");
        assert_eq!(starts.lock().unwrap().len(), before + 1);
    }

    // A region too large, asked for by who shapes and by who writes, which both
    // then give a block that does not exist.
    for shapes in [false, true] {
        let code = Code::new(move |_, _, chunk| {
            if chunk.map(9, 0).is_none() {
                chunk.fill(UNKNOWN);
            }
        })
        .planning(|_, _, region| {
            vec![
                0;
                if region.position()[0] < 5 {
                    1
                } else {
                    (1 << 20) + 1
                }
            ]
        })
        .forming(move |_, _, column| {
            if shapes && column.map(9, 0).is_none() {
                column.set(0, 0, 0, Some(UNKNOWN));
            }
        });
        let stages = stages_of(vec![shaping("test:plans", Some(1), Some(1))], code);
        let def = hills(flat(), vec![used(0, Place::AfterTrees, 0.0)]);
        let error = made(&terrain(&stages, &def).generator(), chunk(0, 0, 0)).expect_err("large");
        assert_eq!(error.stage, "test:plans");
        assert!(error.why.contains("1048577 bytes"), "{error}");
    }
}

#[test]
fn another_value_makes_new_maps_without_a_reload() {
    let (declared, code) = trench();
    let mut world = world(&Jobs::inline(), declared, code);
    let (area, top) = {
        // Where the trench of the region at the origin is: any depth has it there.
        let (declared, code) = trench();
        let def = woods(vec![used(0, Place::BeforeTrees, 6.0)]);
        let generator = terrain(&stages_of(declared, code), &def).generator();
        let row = (0..16)
            .flat_map(|cz| (0..4).map(move |row| (cz, row * 8)))
            .find(|&(cz, z)| Tower::new(&generator, [0, cz]).top(0, z).1 == BRICK);
        let (cz, z) = row.expect("a trench");
        let at = move |y| WorldPos::new(0, y, cz * 32 + i64::from(z));
        let area = StreamArea {
            center: at(0),
            radius: 1,
        };
        (area, move |world: &WorldState| {
            (-20..11).find(|&y| world.block(at(y)) == BRICK)
        })
    };
    // The depth is in the map alone, and no more than 6 by the limit.
    for (depth, floor) in [(6.0, 4), (3.0, 7), (200.0, 4), (1.0, 9), (6.0, 4)] {
        let def = woods(vec![used(0, Place::BeforeTrees, depth)]);
        world.stream(&def, &area).expect("valid");
        world.finish_loading();
        assert_eq!(top(&world), Some(floor), "{depth}");
    }
}
