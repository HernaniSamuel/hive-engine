//! The stages of generation of a hosted game (ADRs 0056, 0059 and 0060): the
//! fixture's ball, its trench and its pair, and small modules that break the
//! rules a built one cannot. What a reload does to the chunks and the orders is
//! tested in `stages`, with linked code; here, that a module's stages go through
//! the same.

use hive_api::{
    Land, Place, StageDef, StageId, StageOp, StageReply, StageUse, StreamArea, TerrainDef,
    WorldGenDef,
};
use hive_world::ChunkBlocks;

use super::*;
use crate::ReloadError;

const GLASS: BlockId = BlockId::new(2);
const GOLD: BlockId = BlockId::new(3);

/// The middle of the ball of the cell at the origin, in the fixture's hills.
fn middle() -> WorldPos {
    let world = hive_worldgen::WorldGenDef {
        seed: 1,
        land: hive_worldgen::Land::Empty,
    };
    let [x, z] = fixture::ball::middle(world.stage_seed("fixture:ball"), [0, 0]);
    WorldPos::new(x, fixture::ball::HEIGHT, z)
}

fn chunk_of(at: WorldPos) -> [i64; 3] {
    [at.x, at.y, at.z].map(|axis| axis.div_euclid(32))
}

/// Numbers as the fixture's options take them.
fn text(numbers: &[i64]) -> String {
    let numbers: Vec<String> = numbers.iter().map(i64::to_string).collect();
    numbers.join(":")
}

/// The options of a fixture that streams the whole ball of [`middle`], of glass, over its
/// hills, and what else `extra` asks for, or instead.
fn ball(extra: &[(&str, &str)]) -> Options {
    let [x, y, z] = chunk_of(middle());
    let options = options(&[
        ("blocks", "fixture:stone,fixture:glass,fixture:gold"),
        ("terrain", "fixture:stone"),
        ("view", &text(&[x, y, z, 2])),
        ("calls", "0"),
        ("ball", "1"),
        ("ball_block", "fixture:glass"),
    ]);
    extra
        .iter()
        .fold(options, |options, (name, value)| options.with(name, value))
}

fn hosted(options: &Options, jobs: Jobs) -> Runner<ModuleGame> {
    let game = ModuleGame::new(module(), options.clone()).expect("the fixture instantiates");
    Runner::with_jobs(game, TickRate::DEFAULT, jobs).expect("the game starts")
}

fn linked(options: &Options, jobs: Jobs) -> Runner<fixture::Fixture> {
    let game = fixture::create(options);
    Runner::with_jobs(game, TickRate::DEFAULT, jobs).expect("the game starts")
}

fn reload(runner: &mut Runner<ModuleGame>, options: Options) -> Result<(), ReloadError> {
    runner.set_options(options);
    runner.reload(module())
}

/// Every chunk of `runner`'s world, by its place.
fn contents<P: Program>(runner: &Runner<P>) -> Vec<([i64; 3], &ChunkBlocks)> {
    let chunks = runner.world().inner().chunks();
    let mut chunks: Vec<_> = chunks
        .map(|(pos, chunk)| ([pos.x(), pos.y(), pos.z()], chunk.content()))
        .collect();
    chunks.sort_by_key(|&(pos, _)| pos);
    chunks
}

/// How many chunks of `runner`'s world have `block`.
fn chunks_with<P: Program>(runner: &Runner<P>, block: BlockId) -> usize {
    let has = |blocks: &ChunkBlocks| {
        let mut blocks = blocks.blocks();
        blocks.any(|(_, id)| id.index() == block.index())
    };
    contents(runner).iter().filter(|(_, c)| has(c)).count()
}

/// The stage that paused `runner`, and why.
fn stage_fault<P: Program>(runner: &Runner<P>) -> (&str, &str) {
    let Some(GameFault::Stage { stage, why }) = runner.fault() else {
        panic!("not a fault of a stage: {:?}", runner.fault());
    };
    (stage, why)
}

#[test]
fn a_hosted_game_and_a_linked_one_make_the_same_world_with_a_stage() {
    // The view and the land of the benchmark `stages`, which has the ground of
    // biomes and a sea under the balls and trees before them.
    let view = options(&[
        ("terrain", "1"),
        ("land", "load"),
        ("view", "0:4:0:12"),
        ("calls", "0"),
    ]);
    let mut worlds = Vec::new();
    // Its stages, each alone, and then all there are, with what the trench asks
    // for from afar.
    for (stages, at_least) in [
        (&[("ball", "1")][..], 100),
        (&[("trench", "1")], 30),
        (
            &[
                ("ball", "1"),
                ("trench", "1"),
                ("trench_far", "1"),
                ("pair", ","),
            ],
            1000,
        ),
    ] {
        let options = stages.iter().fold(view.clone(), |options, (name, text)| {
            options.with(name, text)
        });
        let mut linked = linked(&options, Jobs::new());
        load(&mut linked);
        // The benchmark is of stages that have this much to do there.
        let touched = chunks_with(&linked, ONE);
        assert!(touched >= at_least, "{touched} by {stages:?}");

        let mut hosted = hosted(&options, Jobs::new());
        load(&mut hosted);
        assert_eq!(hosted.fault(), None);
        assert!(contents(&hosted) == contents(&linked), "{stages:?}");
        assert_eq!(files(&mut hosted), files(&mut linked));
        worlds.push(touched);
    }
    assert!(worlds[2] > worlds[0] + worlds[1], "{worlds:?}");
}

/// The fixture's flat land at y -4 around the origin, with what else `extra`
/// asks for.
fn plain(extra: &[(&str, &str)]) -> Options {
    let options = options(&[
        ("blocks", "fixture:stone,fixture:glass,fixture:gold"),
        ("terrain", "fixture:stone"),
        ("calls", "0"),
    ]);
    extra
        .iter()
        .fold(options, |options, (name, value)| options.with(name, value))
}

/// The highest block of the column `(x, z)` between y -32 and 31, and its height.
fn top<P: Program>(runner: &Runner<P>, x: i64, z: i64) -> (i64, BlockId) {
    let at = |y| runner.world().block(WorldPos::new(x, y, z));
    let y = (-32..32).rev().find(|&y| at(y) != BlockId::AIR);
    y.map(|y| (y, at(y))).expect("some ground")
}

#[test]
fn two_stages_shape_one_chunk_column_linked_and_hosted() {
    let options = plain(&[("pair", "fixture:glass,fixture:gold")]);
    let mut linked = linked(&options, Jobs::inline());
    let mut hosted = hosted(&options, Jobs::inline());
    load(&mut linked);
    load(&mut hosted);
    assert_eq!((linked.fault(), hosted.fault()), (None, None));
    assert!(contents(&hosted) == contents(&linked), "the same blocks");
    // In two chunk columns, each given alone.
    for cx in [0, 32] {
        for (x, expected) in [
            (0, (-1, GLASS)),
            (1, (-4, ONE)),
            (2, (-6, GOLD)),
            (3, (-4, ONE)),
            // Heights beyond an `i32`, 5 blocks away at most.
            (4, (1, ONE)),
            (5, (-9, ONE)),
            (31, (4, ONE)),
        ] {
            assert_eq!(top(&hosted, cx + x, 1), expected, "{x}");
            assert_eq!(top(&hosted, cx + x, 2), (-4, ONE), "{x}");
        }
    }
}

#[test]
fn a_region_of_any_size_up_to_1_mib_comes_back_to_the_stage_whole() {
    let trench = |bytes| {
        plain(&[
            ("trench", "1"),
            ("trench_row", "1"),
            ("trench_block", "fixture:gold"),
            ("trench_bytes", bytes),
        ])
    };
    // The stage checks each byte, in the chunks and in their columns. The second
    // row of eight blocks is a trench 6 deep, if the region has room to say so.
    for (bytes, expected) in [
        ("0", (-4, ONE)),
        ("2", (-10, GOLD)),
        ("65537", (-10, GOLD)),
        ("1048576", (-10, GOLD)),
    ] {
        let mut linked = linked(&trench(bytes), Jobs::inline());
        let mut hosted = hosted(&trench(bytes), Jobs::inline());
        load(&mut linked);
        load(&mut hosted);
        assert_eq!((linked.fault(), hosted.fault()), (None, None), "{bytes}");
        assert_eq!(top(&hosted, 5, 8), expected, "{bytes}");
        assert_eq!(top(&hosted, 5, 16), (-4, ONE), "{bytes}");
        assert!(contents(&hosted) == contents(&linked), "{bytes}");
    }
    let mut large = hosted(&trench("1048577"), Jobs::inline());
    large.step();
    large.finish_loading();
    let (stage, why) = stage_fault(&large);
    assert_eq!(stage, "fixture:trench");
    assert!(why.contains("1048577 bytes, more than"), "{why}");
    assert_paused(&mut large);
}

#[test]
fn a_hosted_stage_is_the_same_on_threads_and_inline() {
    let [mut inline, mut threads] =
        [Jobs::inline(), Jobs::new()].map(|jobs| hosted(&ball(&[]), jobs));
    load(&mut inline);
    load(&mut threads);
    assert_eq!(inline.fault(), None);
    assert_eq!(inline.world().block(middle()), GLASS);
    assert!(contents(&inline) == contents(&threads), "the same blocks");

    // The value of the request is the ball's radius.
    let mut small = hosted(&ball(&[("ball_radius", "3")]), Jobs::inline());
    load(&mut small);
    let beside = |by| WorldPos::new(middle().x + by, middle().y, middle().z);
    assert_eq!(small.world().block(beside(3)), GLASS);
    assert_eq!(small.world().block(beside(4)), BlockId::AIR);
    assert_eq!(inline.world().block(beside(40)), GLASS);
}

#[test]
fn a_panic_in_a_stage_pauses_the_game_and_a_mended_module_goes_on() {
    let at = text(&chunk_of(middle()));
    for (broken, said) in [
        (("ball_fails", &*at), "the fixture panics in stage"),
        (("panic", "stages"), "the fixture panics in stages"),
        (("ball_block", "unknown"), "999"),
    ] {
        for jobs in [Jobs::inline(), Jobs::new()] {
            let mut runner = hosted(&ball(&[broken]), jobs);
            steps(&mut runner, 2);
            runner.finish_loading();
            let (stage, why) = stage_fault(&runner);
            assert_eq!(stage, "fixture:ball");
            assert!(why.contains(said), "{why}");
            assert_paused(&mut runner);
            assert!(!runner.world().is_loaded(middle()));
            let ticks = runner.tick();

            assert_eq!(reload(&mut runner, ball(&[])), Ok(()));
            assert_eq!(runner.fault(), None);
            load(&mut runner);
            assert_eq!(runner.fault(), None);
            assert!(runner.tick() > ticks);
            assert_eq!(runner.world().block(middle()), GLASS);

            let mut whole = hosted(&ball(&[]), Jobs::inline());
            load(&mut whole);
            assert!(contents(&runner) == contents(&whole), "{broken:?}");
        }
    }
}

/// The functions `hive_stages` and `hive_stage` of a [`Text`], with these bodies,
/// and one that takes any state back.
macro_rules! stages {
    ($start:literal, $run:literal) => {
        concat!(
            r#"(func (export "hive_stages") (param i32) (result i32) "#,
            $start,
            r#") (func (export "hive_stage") (param i32) (result i32) "#,
            $run,
            r#") (func (export "hive_restore") (param i32) (result i32)
                (i32.store8 (i32.const 1024) (i32.const 0)) (i32.const 1))"#
        )
    };
}

/// [`stages`] with the functions `hive_map` and `hive_shape` too. Leaked, as
/// [`Text`] takes static bodies.
fn planner(run: &str, map: &str, shape: &str) -> &'static str {
    let more = format!(
        r#"(func (export "hive_stages") (param i32) (result i32) (i32.const 0))
           (func (export "hive_stage") (param i32) (result i32) {run})
           (func (export "hive_map") (param i32) (result i32) {map})
           (func (export "hive_shape") (param i32) (result i32) {shape})"#
    );
    more.leak()
}

/// A body of `hive_stage` or `hive_shape` that leaves things as they were.
const UNTOUCHED: &str = "(i32.store8 (i32.const 1024) (i32.const 0)) (i32.const 1)";
/// A body of `hive_map` that gives a region of no bytes.
const NO_BYTES: &str = "(i32.const 0)";

/// A stage that leaves the chunk as it was: [`StageReply::Untouched`].
const IDLE: &str = stages!(
    "(i32.const 0)",
    "(i32.store8 (i32.const 1024) (i32.const 0)) (i32.const 1)"
);

/// A module of the stage `test:text`, whose ticks ask for a world of that alone.
fn text_stage(imports: &str, more: &'static str) -> Text {
    text_stage_of(None, Land::Empty, imports, more)
}

/// [`text_stage`] with a map of regions of one chunk and a say in the ground,
/// over flat land.
fn text_planner(imports: &str, more: &'static str) -> Text {
    let land = TerrainDef {
        base_height: 5.0,
        amplitude: 0.0,
        wavelength: 64.0,
        octaves: 1,
        roughness: 0.5,
        soil_depth: 1,
        surface: BlockId::AIR,
        soil: BlockId::AIR,
        rock: BlockId::AIR,
    };
    text_stage_of(Some(1), Land::Hills(land), imports, more)
}

/// The module of [`text_stage`] and of [`text_planner`]: with `limit`, the side
/// of the map and the limit of the ground.
fn text_stage_of(limit: Option<u16>, land: Land, imports: &str, more: &'static str) -> Text {
    let mut setup = Setup::new(TickRate::DEFAULT);
    let stage = setup
        .stage(StageDef {
            name: "test:text".to_owned(),
            version: 1,
            values: Vec::new(),
            map: limit,
            ground: limit,
        })
        .expect("a new name");
    let mut declared = Vec::new();
    Ok::<_, SetupError>(setup.into_declarations()).encode(&mut declared);
    let mut request = Vec::new();
    let def = WorldGenDef {
        seed: 1,
        land,
        stages: vec![StageUse {
            stage,
            place: Place::AfterTrees,
            values: Vec::new(),
        }],
    };
    let area = StreamArea {
        center: WorldPos::new(0, 0, 0),
        radius: 0,
    };
    (def, area).encode(&mut request);
    let len = request.len();
    let room = Op::Stream.max_reply();
    // Leaked, as `Text` takes static bodies: some hundred bytes a module.
    let tick = format!(
        "(drop (call $stream (i32.const 8192) (i32.const {len}) (i32.const 64) (i32.const {room})))
         (i32.const 0)"
    );
    let imports = format!(
        r#"(import "hive" "stream" (func $stream (param i32 i32 i32 i32) (result i32)))
           {imports}"#
    );
    Text {
        imports: imports.leak(),
        declared,
        tick: tick.leak(),
        request,
        more,
        ..Text::default()
    }
}

/// The game of `text` once its stage had to run.
fn run_text(text: &Text) -> Runner<ModuleGame> {
    let mut runner = text.start().expect("it starts");
    runner.step();
    runner.finish_loading();
    runner
}

#[test]
fn a_stage_that_breaks_the_rules_pauses_the_game_with_its_name() {
    // The bodies and replies above are what the engine takes.
    let mut mended = Vec::new();
    StageReply::Untouched.encode(&mut mended);
    assert_eq!(mended, [0]);
    let whole = run_text(&text_stage("", IDLE));
    assert_eq!(whole.fault(), None);
    assert!(whole.world().is_loaded(WorldPos::new(0, 0, 0)));

    for (imports, more, said) in [
        // No reply has the tag 9.
        (
            "",
            stages!(
                "(i32.const 0)",
                "(i32.store8 (i32.const 1024) (i32.const 9)) (i32.const 1)"
            ),
            "does not decode",
        ),
        // Nor is there one of no bytes, or an answer to the start.
        (
            "",
            stages!("(i32.const 0)", "(i32.const 0)"),
            "does not decode",
        ),
        (
            "",
            stages!("(i32.const 1)", "(i32.const 0)"),
            "does not decode",
        ),
        // The world is the game's alone.
        (
            BLOCK,
            stages!(
                "(i32.const 0)",
                "(call $block (i32.const 0) (i32.const 24) (i32.const 64) (i32.const 2))"
            ),
            "only be reached in a tick",
        ),
        // A chunk is there for `hive_stage`, not before it.
        (
            GROUND,
            stages!(
                "(call $ground (i32.const 0) (i32.const 16) (i32.const 64) (i32.const 23))",
                "(i32.const 0)"
            ),
            "while a stage runs",
        ),
        ("", stages!("(i32.const 0)", "(unreachable)"), ""),
        ("", "", "hive_stages"),
    ] {
        let mut runner = run_text(&text_stage(imports, more));
        let (stage, why) = stage_fault(&runner);
        assert_eq!(stage, "test:text");
        assert!(why.contains(said), "{why}");
        assert_paused(&mut runner);

        let mended = text_stage("", IDLE).compile();
        assert_eq!(runner.reload(&mended), Ok(()));
        runner.step();
        runner.finish_loading();
        assert_eq!(runner.fault(), None);
        assert!(runner.world().is_loaded(WorldPos::new(0, 0, 0)));
    }
}

const GROUND: &str = r#"(import "hive" "stage_ground"
    (func $ground (param i32 i32 i32 i32) (result i32)))"#;

#[test]
fn a_chunk_cannot_be_reached_in_a_tick() {
    assert_eq!(StageOp::Ground.max_reply(), 23);
    let module = Text {
        imports: GROUND,
        tick: "(call $ground (i32.const 0) (i32.const 16) (i32.const 64) (i32.const 23))",
        ..Text::default()
    };
    let fault = module.tick_fault();
    let GameFault::Module(ModuleError::Import { import, message }) = fault else {
        panic!("an import's refusal: {fault:?}");
    };
    assert_eq!(import, "stage_ground");
    assert!(message.contains("while a stage runs"), "{message}");
}

/// The import `name`, and a body that calls it with the `len` bytes at 12 288,
/// where there are zeros, and room for the largest reply there is.
fn call(name: &str, len: usize) -> (String, String) {
    (
        format!(r#"(import "hive" "{name}" (func $op (param i32 i32 i32 i32) (result i32)))"#),
        format!(
            "(drop (memory.grow (i32.const 2)))
             (drop (call $op (i32.const 12288) (i32.const {len}) (i32.const 65536)
                 (i32.const 131072)))"
        ),
    )
}

#[test]
fn a_module_that_plans_or_shapes_against_the_rules_pauses_the_game_with_its_name() {
    let fault = |imports: &str, more| {
        let mut runner = run_text(&text_planner(imports, more));
        if runner.fault().is_none() {
            assert!(runner.world().is_loaded(WorldPos::new(0, 0, 0)));
            return None;
        }
        let (stage, why) = stage_fault(&runner);
        assert_eq!(stage, "test:text");
        let why = why.to_owned();
        assert_paused(&mut runner);
        Some(why)
    };
    assert_eq!(fault("", planner(UNTOUCHED, NO_BYTES, UNTOUCHED)), None);

    // Each import with the bytes of its arguments, and what it is refused with in
    // `hive_stage`, `hive_map` and `hive_shape`, where it is.
    let (chunk, tick) = ("while a stage runs", "only be reached in a tick");
    for (name, len, refused) in [
        ("stage_blocks", 0, [None, Some(chunk), Some(chunk)]),
        ("stage_ground", 16, [None, Some(chunk), Some(chunk)]),
        ("stage_chunk_ground", 16, [None, Some(chunk), Some(chunk)]),
        ("stage_map", 12, [None, Some("runs or shapes"), None]),
        (
            "stage_land",
            28,
            [Some("plans its map"), None, Some("plans its map")],
        ),
        (
            "stage_given",
            0,
            [Some("shapes it"), Some("shapes it"), None],
        ),
        ("block", 24, [Some(tick); 3]),
    ] {
        let (import, body) = call(name, len);
        for (export, refused) in refused.into_iter().enumerate() {
            let mut bodies = [UNTOUCHED, NO_BYTES, UNTOUCHED].map(str::to_owned);
            bodies[export].insert_str(0, &body);
            let [run, map, shape] = &bodies;
            let why = fault(&import, planner(run, map, shape));
            match refused {
                Some(said) => {
                    let why = why.expect("a fault");
                    assert!(why.contains(name) && why.contains(said), "{why}");
                }
                None => assert_eq!(why, None, "{name} in {export}"),
            }
        }
    }

    // A grid of 65 536 columns and as many rows.
    let (import, body) = call("stage_land", 28);
    let large = format!(
        "(i32.store (i32.const 12308) (i32.const 65536))
         (i32.store (i32.const 12312) (i32.const 65536))
         {body} {NO_BYTES}"
    );
    let why = fault(&import, planner(UNTOUCHED, &large, UNTOUCHED)).expect("too large");
    assert!(why.contains("stage_land") && why.contains("range"), "{why}");

    for (map, shape, said) in [
        ("(unreachable)", UNTOUCHED, "stopped"),
        // A region that is not in the module's memory.
        ("(i32.const 70000)", UNTOUCHED, "outside its memory"),
        (NO_BYTES, "(unreachable)", "stopped"),
        // No reply has the tag 9, or no bytes.
        (
            NO_BYTES,
            "(i32.store8 (i32.const 1024) (i32.const 9)) (i32.const 1)",
            "does not decode",
        ),
        (NO_BYTES, "(i32.const 0)", "does not decode"),
    ] {
        let why = fault("", planner(UNTOUCHED, map, shape)).expect("a fault");
        assert!(why.contains(said), "{why}");
    }
    // And one built without them.
    let why = fault("", IDLE).expect("a fault");
    assert!(why.contains("hive_map"), "{why}");
}

#[test]
fn an_error_inside_a_module_s_question_is_reported_and_not_what_it_then_does() {
    let (import, ask) = call("stage_map", 12);
    // The region to the east, and then a trap.
    let run = format!("(i32.store (i32.const 12288) (i32.const 1)) {ask} (unreachable)");
    // After the stage's byte the request has the region's x. That of 1 is a byte
    // above 1 MiB, in 17 pages more.
    let map = "(drop (memory.grow (i32.const 17)))
        (if (result i32) (i32.load8_u (i32.const 1025))
            (then (i32.const 1048577))
            (else (i32.const 0)))";
    let runner = run_text(&text_planner(&import, planner(&run, map, UNTOUCHED)));
    let (stage, why) = stage_fault(&runner);
    assert_eq!(stage, "test:text");
    assert!(why.contains("1048577 bytes"), "{why}");
}

#[test]
fn a_list_of_stages_a_setup_refuses_stops_the_start() {
    let mut setup = Setup::new(TickRate::DEFAULT);
    let def = fixture::ball::declaration(1);
    assert_eq!(setup.stage(def.clone()), Ok(StageId::new(0)));
    let mut declared = setup.into_declarations();
    declared.stages.push(def);
    let mut bytes = Vec::new();
    Ok::<_, SetupError>(declared).encode(&mut bytes);
    let module = Text {
        declared: bytes,
        ..Text::default()
    };
    let refused = SetupError::DuplicateName("fixture:ball".to_owned());
    assert_eq!(
        module.start().expect_err("refused"),
        GameFault::Setup(refused)
    );
}

#[test]
fn a_reloaded_stage_changes_the_land_and_leaves_the_edits() {
    // The edit is in the chunk of the ball's middle, and the ball goes on in the
    // chunk beside it.
    let at = middle();
    let chop = text(&[at.x, at.y, at.z]);
    let side = if at.x.rem_euclid(32) < 16 { -1 } else { 1 };
    let other = WorldPos::new(at.x + 32 * side, at.y, at.z);
    let under = WorldPos::new(at.x, if at.y % 32 == 0 { at.y + 1 } else { at.y - 1 }, at.z);

    for jobs in [Jobs::inline(), Jobs::new()] {
        let mut runner = hosted(&ball(&[("chop", &chop)]), jobs);
        load(&mut runner);
        let blocks =
            |runner: &Runner<ModuleGame>| [at, under, other].map(|at| runner.world().block(at));
        assert_eq!(blocks(&runner), [BlockId::AIR, GLASS, GLASS]);

        // Other code under the same version.
        let gold = ("ball_block", "fixture:gold");
        assert_eq!(reload(&mut runner, ball(&[gold])), Ok(()));
        load(&mut runner);
        assert_eq!(blocks(&runner), [BlockId::AIR, GLASS, GOLD]);

        // Another version is another terrain, with the edit out of view.
        assert_eq!(reload(&mut runner, ball(&[gold, ("ball", "2")])), Ok(()));
        load(&mut runner);
        assert_eq!(blocks(&runner), [GOLD; 3]);

        // And back.
        assert_eq!(reload(&mut runner, ball(&[gold])), Ok(()));
        load(&mut runner);
        assert_eq!(blocks(&runner), [BlockId::AIR, GLASS, GOLD]);
        assert_eq!(runner.fault(), None);
    }
}

#[test]
fn a_reloaded_stage_makes_its_maps_again_and_leaves_an_edited_chunk() {
    let trench = |row, extra: &[(&str, &str)]| {
        let whole = [("trench", "1"), ("trench_row", row), ("chop", "3:-11:9")];
        plain(&[&whole[..], extra].concat())
    };
    for jobs in [Jobs::inline(), Jobs::new()] {
        let mut runner = hosted(&trench("1", &[]), jobs);
        load(&mut runner);
        // The block under the floor at (3, 9) is gone, and that chunk is edited.
        let edited = WorldPos::new(3, -11, 9);
        assert_eq!(runner.world().block(edited), BlockId::AIR);
        let heights = |runner: &Runner<ModuleGame>| {
            [(5, 9), (5, 25), (37, 9), (37, 25)].map(|(x, z)| top(runner, x, z).0)
        };
        assert_eq!(heights(&runner), [-10, -4, -10, -4]);

        // The same version, whose map says another row: the fourth.
        assert_eq!(reload(&mut runner, trench("3", &[])), Ok(()));
        load(&mut runner);
        assert_eq!(heights(&runner), [-10, -4, -4, -10]);
        assert_eq!(runner.world().block(edited), BlockId::AIR);

        // And another version, which is another terrain.
        let version = [("trench", "2"), ("chop", "")];
        assert_eq!(reload(&mut runner, trench("3", &version)), Ok(()));
        load(&mut runner);
        assert_eq!(heights(&runner), [-4, -10, -4, -10]);
        assert_eq!(runner.fault(), None);
    }
}

#[test]
fn a_reload_while_the_old_module_s_jobs_run_ends_with_the_new_land() {
    let gold = ball(&[("ball_block", "fixture:gold")]);
    let mut runner = hosted(&ball(&[]), Jobs::new());
    runner.step();
    assert_eq!(reload(&mut runner, gold.clone()), Ok(()));
    load(&mut runner);
    assert_eq!(chunks_with(&runner, GLASS), 0);
    let mut whole = hosted(&gold, Jobs::inline());
    load(&mut whole);
    assert!(contents(&runner) == contents(&whole), "the same blocks");
}
