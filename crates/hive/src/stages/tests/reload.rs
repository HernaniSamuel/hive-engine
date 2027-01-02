//! What a reload does to a world with stages (ADR 0057): other code under the
//! declarations of the old one, or not. The code is linked here, where a test
//! says what each one writes; `module_game` has the modules.

use super::*;
use crate::{Over, Shape};

/// Code that makes every chunk of `block`.
fn filled(block: hive_api::BlockId) -> Code {
    Code::new(move |_, _, chunk| chunk.fill(block))
}

/// [`filled`], but for the chunk `bad`, where it fails.
fn failing(block: hive_api::BlockId, bad: [i64; 3]) -> Code {
    let [x, y, z] = bad;
    let bad = hive_api::ChunkPos::new(x, y, z).expect("in range");
    Code::new(move |_, _, chunk| {
        let fails = chunk.position() == bad;
        chunk.fill(if fails { UNKNOWN } else { block });
    })
}

/// The stage of these tests, of the version given.
fn version(version: u32) -> StageDef {
    StageDef {
        version,
        ..declared("test:floor")
    }
}

/// The world of the stage alone, with `value`.
fn floor(value: f32) -> crate::WorldGenDef {
    empty(vec![used(0, Place::AfterTrees, value)])
}

/// Replaces the game's stages in `world`, as the reload of a module does.
fn swap(world: &mut WorldState, stages: Vec<StageDef>, code: Code) {
    let (biomes, trees) = biomes();
    world.reload(registry(), 0, &biomes, &trees);
    world.set_stages(stages, Some(code.into()), &Jobs::inline());
}

/// What a tick does around a game that asks for nothing.
fn idle(world: &mut WorldState) {
    world.receive_chunks();
    world.update_stream();
}

/// A block of the chunk `(x, y, z)`.
fn block_of(x: i64, y: i64, z: i64) -> WorldPos {
    WorldPos::new(x * 32 + 1, y * 32 + 2, z * 32 + 3)
}

/// The block under one of [`block_of`], in the same chunk.
fn below(at: WorldPos) -> WorldPos {
    WorldPos::new(at.x, at.y - 1, at.z)
}

/// An order of `block` at `at` alone.
fn order(at: WorldPos, block: hive_api::BlockId) -> Fill {
    Fill {
        shape: Shape::Box { from: at, to: at },
        block,
        over: Over::Any,
    }
}

fn far_area(x: i64) -> StreamArea {
    StreamArea {
        center: WorldPos::new(x * 32, 0, 0),
        radius: 1,
    }
}

/// The chunks that [`AREA`] loads.
fn near() -> impl Iterator<Item = [i64; 3]> {
    let line = || -2..=2_i64;
    line()
        .flat_map(move |x| line().flat_map(move |y| line().map(move |z| [x, y, z])))
        .filter(|[x, y, z]| x * x + y * y + z * z <= 4)
}

/// How many of the loaded chunks are wholly of `block`.
fn wholly(world: &WorldState, block: hive_api::BlockId) -> usize {
    let chunks = world.inner().chunks();
    let of_block = |id: BlockId| id.index() == block.index();
    chunks
        .filter(|(_, chunk)| chunk.uniform().is_some_and(of_block))
        .count()
}

fn versions(world: &WorldState) -> Vec<(ChunkPos, u64)> {
    let chunks = world.inner().chunks();
    chunks.map(|(pos, chunk)| (pos, chunk.version())).collect()
}

#[test]
fn new_code_makes_again_every_chunk_that_no_one_edited() {
    let jobs = Jobs::inline();
    let mut world = world(&jobs, vec![version(1)], filled(STONE));
    load(&mut world, &floor(1.0));
    let all = near().count();
    assert_eq!(wholly(&world, STONE), all);
    world.set_block(block_of(0, 0, 0), BRICK).expect("loaded");

    swap(&mut world, vec![version(1)], filled(WOOD));
    // Nothing better is there yet, and the game asked for nothing.
    assert_eq!(wholly(&world, STONE), all - 1);
    idle(&mut world);
    // The new chunks are on their way, and one of the old is written to.
    assert!(world.generating() > 0);
    world.set_block(block_of(1, 0, 0), BRICK).expect("loaded");
    world.finish_loading();
    assert_eq!(wholly(&world, WOOD), all - 2);
    let edited = |world: &WorldState| {
        for x in [0, 1] {
            assert_eq!(world.block(block_of(x, 0, 0)), BRICK);
            // The rest of an edited chunk is as it was.
            assert_eq!(world.block(below(block_of(x, 0, 0))), STONE);
        }
    };
    edited(&world);

    // The request that the new code makes is the one in force.
    let generated = world.chunks_generated();
    load(&mut world, &floor(1.0));
    assert_eq!(world.chunks_generated(), generated);
    // The edits leave and come back.
    world.stream(&floor(1.0), &far_area(50)).expect("valid");
    world.finish_loading();
    assert!(!world.is_loaded(block_of(0, 0, 0)));
    load(&mut world, &floor(1.0));
    edited(&world);
    assert_eq!(wholly(&world, WOOD), all - 2);
}

#[test]
fn what_the_old_code_was_still_making_is_made_again() {
    // None, some and all of the jobs done as the reload comes, on this thread
    // and on others.
    for (jobs, done) in [
        (Jobs::inline(), 0),
        (Jobs::inline(), 10),
        (Jobs::inline(), usize::MAX),
        (Jobs::new(), 0),
    ] {
        let mut world = world(&jobs, vec![version(1)], filled(STONE));
        world.stream(&floor(1.0), &AREA).expect("valid");
        idle(&mut world);
        for _ in 0..done {
            if !jobs.run_one() {
                break;
            }
        }
        swap(&mut world, vec![version(1)], filled(WOOD));
        idle(&mut world);
        world.finish_loading();
        assert_eq!(wholly(&world, WOOD), near().count(), "{done}");
    }
}

#[test]
fn a_reload_that_changes_no_stage_changes_no_chunk() {
    let mut world = world(&Jobs::inline(), vec![version(1)], filled(STONE));
    load(&mut world, &floor(1.0));
    world.set_block(block_of(0, 0, 0), BRICK).expect("loaded");
    let (before, generated) = (versions(&world), world.chunks_generated());
    swap(&mut world, vec![version(1)], filled(STONE));
    world.finish_loading();
    // The engine cannot know it, so it made them again.
    let made = world.chunks_generated() - generated;
    assert_eq!(made as usize, near().count() - 1);
    assert_eq!(versions(&world), before);

    // A world that lists no stage has nothing to make again.
    load(&mut world, &empty(Vec::new()));
    let generated = world.chunks_generated();
    swap(&mut world, vec![version(1)], filled(WOOD));
    world.finish_loading();
    assert_eq!(world.chunks_generated(), generated);
}

#[test]
fn an_error_of_the_old_code_after_the_reload_pauses_nothing() {
    let jobs = Jobs::inline();
    let mut world = world(&jobs, vec![version(1)], failing(STONE, [1, 0, 0]));
    world.stream(&floor(1.0), &AREA).expect("valid");
    world.update_stream();
    world.fill(&order(block_of(1, 0, 0), BRICK)).expect("valid");
    while jobs.run_one() {}

    swap(&mut world, vec![version(1)], filled(WOOD));
    world.receive_chunks();
    assert_eq!(world.stage_error(), None);
    world.update_stream();
    world.finish_loading();
    assert_eq!(world.stage_error(), None);
    // Made by the new code, with the order it was owed.
    assert_eq!(world.block(block_of(1, 0, 0)), BRICK);
    assert_eq!(world.block(below(block_of(1, 0, 0))), WOOD);
    assert_eq!(wholly(&world, WOOD), near().count() - 1);
}

#[test]
fn a_chunk_that_failed_loads_with_its_orders_from_mended_code() {
    // The new game asks for nothing in its first tick, or for what is refused.
    for refused in [false, true] {
        let mut world = world(&Jobs::inline(), vec![version(1)], failing(STONE, [1, 0, 0]));
        world.stream(&floor(1.0), &AREA).expect("valid");
        world.fill(&order(block_of(1, 0, 0), BRICK)).expect("valid");
        world.finish_loading();
        let error = world.stage_error().expect("failed");
        assert_eq!(error.stage, "test:floor");
        assert!(!world.is_loaded(block_of(1, 0, 0)));
        assert_eq!(world.waiting(), 1, "the order is owed");

        swap(&mut world, vec![version(1)], filled(WOOD));
        assert_eq!(world.stage_error(), None);
        world.receive_chunks();
        if refused {
            assert_eq!(
                world.stream(&floor(f32::NAN), &AREA),
                Err(StreamError::Stage(StageId::new(0)))
            );
        }
        world.update_stream();
        world.finish_loading();
        assert_eq!(world.waiting(), 0);
        assert_eq!(world.block(block_of(1, 0, 0)), BRICK);
        assert_eq!(world.block(below(block_of(1, 0, 0))), WOOD);
        assert_eq!(wholly(&world, WOOD), near().count() - 1);
    }
}

#[test]
fn another_version_leaves_the_old_chunks_until_it_is_asked_for() {
    for refused in [false, true] {
        let jobs = Jobs::inline();
        let mut world = world(&jobs, vec![version(1)], filled(STONE));
        world.stream(&floor(1.0), &AREA).expect("valid");
        idle(&mut world);
        // Partly loaded.
        for _ in 0..10 {
            jobs.run_one();
        }
        world.receive_chunks();
        let at = block_of(0, 0, 0);
        world.set_block(at, BRICK).expect("loaded, being nearest");

        swap(&mut world, vec![version(2)], filled(WOOD));
        world.receive_chunks();
        if refused {
            let radius = hive_api::MAX_STREAM_RADIUS + 1;
            let too_far = StreamArea { radius, ..AREA };
            assert_eq!(
                world.stream(&floor(1.0), &too_far),
                Err(StreamError::RadiusTooLarge)
            );
        }
        world.update_stream();
        world.finish_loading();
        // The rest came from the old code, the only one that has that version.
        assert_eq!(wholly(&world, STONE), near().count() - 1);
        assert_eq!(world.chunks_generated() as usize, near().count());
        assert_eq!(world.block(at), BRICK);

        // Asked for, it is another terrain, without the edit.
        load(&mut world, &floor(1.0));
        assert_eq!(wholly(&world, WOOD), near().count());
        // Which comes back with its version.
        swap(&mut world, vec![version(1)], filled(GRASS));
        load(&mut world, &floor(1.0));
        assert_eq!(world.block(at), BRICK);
        assert_eq!(world.block(below(at)), STONE);
        assert_eq!(wholly(&world, GRASS), near().count() - 1);
    }
}

#[test]
fn chunks_of_another_terrain_made_before_the_reload_are_made_again() {
    // The second terrain is asked for, so the first is out of view but loaded;
    // then the code changes, and the first is asked for again.
    let jobs = Jobs::inline();
    let mut world = world(&jobs, vec![version(1)], filled(STONE));
    load(&mut world, &floor(1.0));
    world.set_block(block_of(0, 0, 0), BRICK).expect("loaded");
    world.stream(&floor(2.0), &AREA).expect("valid");
    swap(&mut world, vec![version(1)], filled(WOOD));
    world.stream(&floor(1.0), &AREA).expect("valid");
    world.update_stream();
    assert_eq!(wholly(&world, STONE), near().count() - 1);
    world.finish_loading();
    assert_eq!(wholly(&world, WOOD), near().count() - 1);
    assert_eq!(world.block(block_of(0, 0, 0)), BRICK);
}

#[test]
fn a_chunk_that_only_gone_code_can_make_stays_out_and_pauses_nothing() {
    let jobs = Jobs::inline();
    let mut world = world(&jobs, vec![version(1)], failing(STONE, [1, 0, 0]));
    world.stream(&floor(1.0), &AREA).expect("valid");
    world.fill(&order(block_of(1, 0, 0), BRICK)).expect("valid");
    world.fill(&order(block_of(0, 1, 0), BRICK)).expect("valid");
    world.update_stream();

    swap(&mut world, vec![version(2)], filled(WOOD));
    // Both end.
    world.finish_orders();
    world.finish_loading();
    assert_eq!(world.stage_error(), None);
    // The other chunk got its order, and that of this one is lost.
    assert_eq!(world.waiting(), 0);
    assert_eq!(world.block(block_of(0, 1, 0)), BRICK);
    assert!(!world.is_loaded(block_of(1, 0, 0)));
    assert_eq!(wholly(&world, STONE), near().count() - 2);
    // Nor is it tried for ever.
    idle(&mut world);
    assert_eq!(world.generating(), 0);

    load(&mut world, &floor(1.0));
    assert_eq!(wholly(&world, WOOD), near().count());
}

#[test]
fn orders_survive_a_reload_over_the_code_that_has_their_stage() {
    // In the requested terrain and in another, with no job of theirs done, or
    // with all.
    for (next, expected) in [(1, WOOD), (2, STONE)] {
        for done in [false, true] {
            let jobs = Jobs::inline();
            let mut world = world(&jobs, vec![version(1)], filled(STONE));
            for (value, x) in [(1.0, 20), (2.0, 40)] {
                world.stream(&floor(value), &AREA).expect("valid");
                world.fill(&order(block_of(x, 0, 0), BRICK)).expect("valid");
            }
            idle(&mut world);
            while done && jobs.run_one() {}

            swap(&mut world, vec![version(next)], filled(WOOD));
            world.finish_orders();
            assert_eq!(world.waiting(), 0);
            // Seen with the code of their version, which makes other chunks of
            // another block than either.
            swap(&mut world, vec![version(1)], filled(GRASS));
            for (value, x) in [(1.0, 20), (2.0, 40)] {
                world.stream(&floor(value), &far_area(x)).expect("valid");
                world.finish_loading();
                let case = format!("{next} {done} {value}");
                assert_eq!(world.block(block_of(x, 0, 0)), BRICK, "{case}");
                assert_eq!(world.block(below(block_of(x, 0, 0))), expected, "{case}");
                assert_eq!(wholly(&world, GRASS), near().count() - 1, "{case}");
            }
        }
    }
}

#[test]
fn the_map_and_the_ground_declared_now_hold_for_the_new_code() {
    // The floor is five blocks up, as far as the limit lets it, and its block
    // says how long the sides of the map's regions are.
    let code = || {
        Code::new(|_, _, _| {})
            .planning(|_, _, region| vec![(region.side() / 32) as u8])
            .forming(|_, _, column| {
                let side = column.map(0, 0).expect("it has a map")[0];
                let block = if side == 1 { BRICK } else { WOOD };
                for (x, z) in (0..32).flat_map(|x| (0..32).map(move |z| (x, z))) {
                    column.set(x, z, column.given(x, z).height + 5, Some(block));
                }
            })
    };
    let with = |map, ground| {
        vec![StageDef {
            map: Some(map),
            ground: Some(ground),
            ..version(1)
        }]
    };
    let def = crate::WorldGenDef {
        land: crate::Land::Hills(flat()),
        ..floor(1.0)
    };
    let mut world = world(&Jobs::inline(), with(1, 1), code());
    load(&mut world, &def);
    let top = |world: &WorldState, x| {
        let at = |&y: &i64| world.block(WorldPos::new(x, y, 0)) != AIR;
        let y = (0..32).rev().find(at).expect("some ground");
        (y, world.block(WorldPos::new(x, y, 0)))
    };
    assert_eq!([top(&world, 1), top(&world, 33)], [(11, BRICK); 2]);
    world
        .set_block(WorldPos::new(5, 20, 5), STONE)
        .expect("loaded");

    // Under the same version, so it is the same terrain: the edited chunk stays.
    swap(&mut world, with(2, 3), code());
    world.finish_loading();
    assert_eq!([top(&world, 1), top(&world, 33)], [(11, BRICK), (13, WOOD)]);
}

#[test]
fn stages_and_values_go_over_by_name() {
    let two = |name: &str, values: [&str; 2]| StageDef {
        name: name.to_owned(),
        version: 1,
        values: values.map(str::to_owned).to_vec(),
        ..StageDef::default()
    };
    let listed = |stage, values: [f32; 2]| StageUse {
        values: values.to_vec(),
        ..used(stage, Place::AfterTrees, 0.0)
    };
    // Writes the number of the stage at the height that its first value gives.
    let code = || {
        Code::new(|world, stage, chunk| {
            let start = world.stages.iter().find(|start| start.stage == stage);
            let height = start.expect("listed").values[0] as u8;
            let block = [GRASS, STONE][stage.index()];
            chunk.set(local(0, height, 0), block);
        })
    };
    let first = vec![
        two("test:a", ["low", "high"]),
        two("test:b", ["low", "high"]),
    ];
    let mut world = world(&Jobs::inline(), first, code());
    load(
        &mut world,
        &empty(vec![listed(0, [1.0, 2.0]), listed(1, [3.0, 4.0])]),
    );
    let blocks = |world: &WorldState| [1, 2, 3, 4].map(|y| world.block(WorldPos::new(0, y, 0)));
    assert_eq!(blocks(&world), [GRASS, AIR, STONE, AIR]);
    world
        .set_block(WorldPos::new(9, 9, 9), BRICK)
        .expect("loaded");
    let far = |world: &WorldState| [1, 2, 3, 4].map(|y| world.block(WorldPos::new(32, y, 0)));

    // The other way round, both: no terrain changes by that.
    let second = vec![
        two("test:b", ["high", "low"]),
        two("test:a", ["high", "low"]),
    ];
    swap(&mut world, second, code());
    world.finish_loading();
    assert_eq!(far(&world), [AIR, STONE, AIR, GRASS]);
    let generated = world.chunks_generated();
    load(
        &mut world,
        &empty(vec![listed(1, [2.0, 1.0]), listed(0, [4.0, 3.0])]),
    );
    assert_eq!(world.chunks_generated(), generated, "the same request");
    assert_eq!(world.block(WorldPos::new(9, 9, 9)), BRICK);

    // One of the two is gone, or has another value: the old code goes on.
    for gone in [
        vec![two("test:a", ["low", "high"])],
        vec![
            two("test:a", ["low", "high"]),
            two("test:b", ["low", "height"]),
        ],
    ] {
        swap(&mut world, gone, code());
        world.finish_loading();
        assert_eq!(world.chunks_generated(), generated);
    }
}

#[test]
fn a_copy_goes_with_the_next_chunk_after_its_source() {
    // Whether the new game has stages, which its next chunk runs, or has none.
    for stages in [vec![version(2)], Vec::new()] {
        let jobs = Jobs::inline();
        let code = filled(STONE);
        let held = Arc::clone(&code.starts);
        let mut world = world(&jobs, vec![version(1)], code);
        load(&mut world, &floor(1.0));
        // Here, in the source and in this thread's copy.
        assert_eq!(Arc::strong_count(&held), 3);

        let (biomes, trees) = biomes();
        world.reload(registry(), 0, &biomes, &trees);
        let code = (!stages.is_empty()).then(|| filled(WOOD).into());
        let listed = if stages.is_empty() {
            empty(Vec::new())
        } else {
            floor(1.0)
        };
        world.set_stages(stages, code, &jobs);
        // The request holds it until it changes.
        assert_eq!(Arc::strong_count(&held), 3);
        world.stream(&listed, &AREA).expect("valid");
        world.update_stream();
        assert_eq!(Arc::strong_count(&held), 2);
        assert!(jobs.run_one());
        assert_eq!(Arc::strong_count(&held), 1);
    }
}

/// Where the code of the random game marks each chunk: with a block of its own,
/// and with one by the value of the request.
const MARKS: [[i64; 3]; 2] = [[0, 0, 0], [1, 0, 0]];
/// Where that game writes in a chunk: by itself, and with an order.
const WRITTEN: [[i64; 3]; 2] = [[5, 5, 5], [6, 6, 6]];

/// By the value of the request and the chunk, what was written at [`WRITTEN`].
type Edits = std::collections::BTreeMap<(u64, [i64; 3]), [hive_api::BlockId; 2]>;

/// Code that writes [`MARKS`].
fn marking(code: u16) -> Code {
    Code::new(move |world, _, chunk| {
        let value = world.stages[0].values[0] as u16;
        for ([x, y, z], block) in MARKS.into_iter().zip([code, value]) {
            let at = local(x as u8, y as u8, z as u8);
            chunk.set(at, hive_api::BlockId::new(block));
        }
    })
}

/// The block at `local` in `chunk`.
fn inside(chunk: [i64; 3], local: [i64; 3]) -> WorldPos {
    let [x, y, z] = [0, 1, 2].map(|axis| chunk[axis] * 32 + local[axis]);
    WorldPos::new(x, y, z)
}

/// The value and the centre of the request in force.
fn asked(world: &WorldState) -> (u64, [i64; 3]) {
    let view = world.terrain_in_view().expect("requested");
    let value = view.def.stages()[0].values[0].1;
    (
        value as u64,
        [view.center.x(), view.center.y(), view.center.z()],
    )
}

/// Loads the request in force and checks each of its chunks: of the value it
/// asks for, with every edit, and made by `code` if it has none. Gives how many
/// have none.
fn assert_view(world: &mut WorldState, code: u16, edits: &Edits) -> usize {
    world.finish_loading();
    let (value, center) = asked(world);
    let mut whole = 0;
    for offset in near() {
        let chunk = [0, 1, 2].map(|axis| center[axis] + offset[axis]);
        let read = |local| world.block(inside(chunk, local));
        let [by, of] = MARKS.map(read);
        assert_eq!(of.index() as u64, value, "{chunk:?}");
        if let Some(&written) = edits.get(&(value, chunk)) {
            assert_eq!(WRITTEN.map(read), written, "{value} {chunk:?}");
        } else {
            assert_eq!(by, hive_api::BlockId::new(code), "{value} {chunk:?}");
            whole += 1;
        }
    }
    whole
}

#[test]
fn any_order_of_reloads_requests_and_edits_keeps_every_edit_and_shows_the_new_code() {
    // A xorshift, as `streaming`'s tests have it.
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut random = move |below: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state % below
    };
    let jobs = Jobs::inline();
    let mut code = 1;
    let mut world = world(&jobs, vec![version(1)], marking(code));
    let mut edits = Edits::new();
    let request = |world: &mut WorldState, value: u64, center| {
        let center = inside(center, [0; 3]);
        let area = StreamArea { center, radius: 1 };
        world.stream(&floor(value as f32), &area).expect("valid");
    };
    request(&mut world, 1, [0; 3]);
    let (mut views, mut whole) = (0, 0);
    for _ in 0..3000 {
        world.receive_chunks();
        let (mut value, mut center) = asked(&world);
        match random(12) {
            0 => center[random(3) as usize] += 1 - 2 * random(2) as i64,
            1 => value = 1 + random(4),
            2 => {
                // The next block, so that two in turn are never the same.
                code = 1 + code % 4;
                swap(&mut world, vec![version(1)], marking(code));
            }
            3..=7 => {
                let chunk = center.map(|c| c + random(5) as i64 - 2);
                let block = hive_api::BlockId::new(1 + random(4) as u16);
                let how = random(2) as usize;
                let place = inside(chunk, WRITTEN[how]);
                // What is written in a loaded chunk is of the terrain that it
                // shows, which the request may have left.
                let loaded = world.is_loaded(place);
                let of = if loaded {
                    world.block(inside(chunk, MARKS[1])).index() as u64
                } else {
                    value
                };
                if how == 1 {
                    world.fill(&order(place, block)).expect("valid");
                } else if loaded {
                    world.set_block(place, block).expect("loaded");
                }
                if how == 1 || loaded {
                    edits.entry((of, chunk)).or_insert([AIR; 2])[how] = block;
                }
            }
            _ => {}
        }
        // Not in every tick: the first after a reload may ask for nothing.
        if random(4) > 0 {
            request(&mut world, value, center);
        }
        world.update_stream();
        for _ in 0..random(30) {
            jobs.run_one();
        }
        if random(20) == 0 {
            whole += assert_view(&mut world, code, &edits);
            views += 1;
        }
    }
    assert!(views > 100 && whole > 1000, "{views} {whole}");
    assert!(edits.len() > 300, "{}", edits.len());

    world.finish_orders();
    for &(value, chunk) in edits.keys() {
        request(&mut world, value, chunk);
        assert_view(&mut world, code, &edits);
    }
}
