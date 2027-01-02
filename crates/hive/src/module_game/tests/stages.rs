//! The stages of generation of a hosted game (ADR 0056): the fixture's ball,
//! and small modules that break the rules a built one cannot. What a reload does
//! to the chunks and the orders is tested in `stages`, with linked code; here,
//! that a module's stages go through the same.

use hive_api::{Land, Place, StageId, StageOp, StageReply, StageUse, StreamArea, WorldGenDef};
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
    let options = options(&[
        ("terrain", "1"),
        ("land", "load"),
        ("view", "0:4:0:12"),
        ("calls", "0"),
        ("ball", "1"),
    ]);
    let mut linked = linked(&options, Jobs::new());
    load(&mut linked);
    // The benchmark is of a stage that has this much to do there.
    let touched = chunks_with(&linked, ONE);
    assert!(touched >= 100, "{touched}");

    let mut hosted = hosted(&options, Jobs::new());
    load(&mut hosted);
    assert_eq!(hosted.fault(), None);
    assert!(contents(&hosted) == contents(&linked), "the same blocks");
    assert_eq!(files(&mut hosted), files(&mut linked));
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

/// A stage that leaves the chunk as it was: [`StageReply::Untouched`].
const IDLE: &str = stages!(
    "(i32.const 0)",
    "(i32.store8 (i32.const 1024) (i32.const 0)) (i32.const 1)"
);

/// A module of the stage `test:text`, whose ticks ask for a world of that alone.
fn text_stage(imports: &str, more: &'static str) -> Text {
    let mut setup = Setup::new(TickRate::DEFAULT);
    let stage = setup
        .stage(StageDef {
            name: "test:text".to_owned(),
            version: 1,
            values: Vec::new(),
            ..StageDef::default()
        })
        .expect("a new name");
    let mut declared = Vec::new();
    Ok::<_, SetupError>(setup.into_declarations()).encode(&mut declared);
    let mut request = Vec::new();
    let def = WorldGenDef {
        seed: 1,
        land: Land::Empty,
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
fn a_module_that_has_a_map_or_shapes_the_ground_does_not_start_yet() {
    let whole = ("trench", "1");
    let game = ModuleGame::new(module(), ball(&[whole])).expect("it instantiates");
    let fault = Runner::new(game, TickRate::DEFAULT).expect_err("refused");
    let GameFault::Stage { stage, why } = &fault else {
        panic!("not of a stage: {fault:?}");
    };
    assert_eq!(stage, "fixture:trench");
    assert!(why.contains("cannot have a map"), "{why}");

    for (map, ground) in [(Some(16), None), (None, Some(6))] {
        let mut setup = Setup::new(TickRate::DEFAULT);
        let def = StageDef {
            map,
            ground,
            ..fixture::ball::declaration(1)
        };
        setup.stage(def).expect("a good declaration");
        let mut declared = Vec::new();
        Ok::<_, SetupError>(setup.into_declarations()).encode(&mut declared);
        let module = Text {
            declared,
            ..Text::default()
        };
        let fault = module.start().expect_err("refused");
        assert!(matches!(fault, GameFault::Stage { .. }), "{fault:?}");
    }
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
