//! Hosting, on the module built from `hive-api`'s example `module_fixture`,
//! and on small modules written in the text format that break the rules a
//! built one cannot.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::sync::OnceLock;
use std::time::Duration;

use hive_api::wire::{ABI, Wire};
use hive_api::{
    BiomeDef, BlockDef, BlockTextures, Climate, Color, Crown, CrownShape, Declarations, Growth,
    HighGround, StageDef, TerrainDef, TextureId, TreeDef,
};
use hive_jobs::Jobs;

use super::*;
use crate::{BlockId, Button, Program, Runner, Setting, Tick, WorldPos};

mod reload;

#[path = "../../tests/support/fixture.rs"]
mod build;
// The fixture is written to be a crate of its own.
#[allow(unreachable_pub)]
#[path = "../../../hive-api/examples/module_fixture.rs"]
pub(crate) mod fixture;

/// The fixture, built once for all the tests.
pub(crate) fn module() -> &'static Module {
    static MODULE: OnceLock<Module> = OnceLock::new();
    MODULE.get_or_init(|| Module::compile(&build::wasm()).expect("the fixture compiles"))
}

/// A file as the fixture's options take it.
#[cfg(feature = "client")]
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    })
}

/// The names and contents of the files `runner` saves.
fn files<P: Program>(runner: &mut Runner<P>) -> Vec<(String, Vec<u8>)> {
    runner
        .save()
        .into_iter()
        .map(|file| (file.name, file.parts.concat()))
        .collect()
}

pub(crate) fn options(pairs: &[(&str, &str)]) -> Options {
    pairs.iter().fold(Options::new(), |options, (name, text)| {
        options.with(name, text)
    })
}

pub(crate) fn game(pairs: &[(&str, &str)]) -> ModuleGame {
    ModuleGame::new(module(), options(pairs)).expect("the fixture instantiates")
}

fn start(pairs: &[(&str, &str)]) -> Runner<ModuleGame> {
    Runner::with_jobs(game(pairs), TickRate::DEFAULT, Jobs::inline()).expect("the game starts")
}

/// The number of ticks the state of the fixture says it ran.
fn ticks_in(state: &[u8]) -> u64 {
    u64::from_le_bytes(state[..8].try_into().expect("a state of the fixture"))
}

fn steps<P: Program>(runner: &mut Runner<P>, count: u32) {
    for _ in 0..count {
        runner.step();
    }
}

fn panic_of(fault: &GameFault) -> &str {
    let GameFault::Panic(message) = fault else {
        panic!("not a panic: {fault:?}");
    };
    message
}

const ONE: BlockId = BlockId::new(1);

#[test]
fn a_hosted_game_does_what_the_linked_one_does() {
    let pairs = [("blocks", "fixture:stone,fixture:glass")];
    let mut hosted = start(&pairs);
    let mut linked = Runner::with_jobs(
        fixture::create(&options(&pairs)),
        TickRate::DEFAULT,
        Jobs::inline(),
    )
    .expect("the game starts");
    let (mut hosted_frame, mut linked_frame) = (Frame::default(), Frame::default());
    let (mut hosted_sounds, mut linked_sounds) = (Vec::new(), Vec::new());
    for tick in 0..70 {
        let down = tick % 10 < 3;
        hosted.input_button(Button::Space, down, false);
        linked.input_button(Button::Space, down, false);
        hosted.frame(Duration::from_millis(40));
        linked.frame(Duration::from_millis(40));
        hosted.present(&mut hosted_frame);
        linked.present(&mut linked_frame);
        assert_eq!(hosted_frame, linked_frame, "frame {tick}");
        hosted.take_sounds(&mut hosted_sounds);
        linked.take_sounds(&mut linked_sounds);
    }
    assert_eq!(hosted.fault(), None);
    assert_eq!(hosted.tick(), linked.tick());
    assert!(!hosted_sounds.is_empty());
    assert_eq!(hosted_sounds, linked_sounds);
    for x in 0..hosted.tick().0 as i64 {
        let at = WorldPos::new(x, 0, 0);
        assert_eq!(hosted.world().block(at), ONE);
        assert_eq!(linked.world().block(at), ONE);
    }
    // The state and the parameters are saved as a linked game's are.
    assert_eq!(files(&mut hosted), files(&mut linked));
}

#[test]
fn a_hosted_game_and_a_linked_one_give_the_same_world_with_orders() {
    let pairs = [("blocks", "fixture:stone,fixture:glass"), ("fill", "1")];
    let mut hosted = start(&pairs);
    let mut linked = Runner::with_jobs(
        fixture::create(&options(&pairs)),
        TickRate::DEFAULT,
        Jobs::inline(),
    )
    .expect("the game starts");
    steps(&mut hosted, 40);
    steps(&mut linked, 40);
    assert_eq!(hosted.fault(), None);
    let glass = BlockId::new(2);
    let mut ordered = 0;
    for x in -4..44 {
        for y in -3..4 {
            for z in -3..4 {
                let at = WorldPos::new(x, y, z);
                let block = hosted.world().block(at);
                assert_eq!(block, linked.world().block(at), "{at:?}");
                ordered += u32::from(block == glass);
            }
        }
    }
    assert!(ordered > 0);
    // Two refusals a tick, the same ones on both sides; the state read is the
    // one taken after 30 ticks.
    assert_eq!(files(&mut hosted), files(&mut linked));
    assert_eq!(hosted.simulation().last_state()[8..], 60_u64.to_le_bytes());
}

#[test]
fn a_hosted_tick_streams_the_terrain() {
    let mut runner = start(&[("terrain", "1")]);
    runner.step();
    runner.finish_loading();
    assert_eq!(runner.fault(), None);
    assert_eq!(runner.world().block(WorldPos::new(5, -10, 5)), ONE);
    assert!(!runner.world().is_loaded(WorldPos::new(10_000, 0, 0)));
}

#[test]
fn the_state_is_taken_as_the_game_starts_and_every_second_of_ticks() {
    let mut runner = start(&[]);
    assert_eq!(ticks_in(runner.simulation().last_state()), 0);
    steps(&mut runner, 29);
    assert_eq!(ticks_in(runner.simulation().last_state()), 0);
    runner.step();
    assert_eq!(ticks_in(runner.simulation().last_state()), 30);
    steps(&mut runner, 31);
    assert_eq!(ticks_in(runner.simulation().last_state()), 60);
}

#[test]
fn ids_the_game_did_not_declare_are_refused_and_it_goes_on() {
    let mut runner = start(&[("bad_ids", "1")]);
    steps(&mut runner, 30);
    assert_eq!(runner.fault(), None);
    let state = runner.simulation().last_state();
    assert_eq!(state[8..], 60_u64.to_le_bytes());
    assert_eq!(runner.world().block(WorldPos::new(0, 1, 0)), BlockId::AIR);
}

#[test]
fn a_panic_as_the_game_starts_stops_it_from_starting() {
    for entry in ["create", "init", "save"] {
        let fault =
            Runner::new(game(&[("panic", entry)]), TickRate::DEFAULT).expect_err("the start fails");
        let message = panic_of(&fault);
        // What it said and where.
        assert!(
            message.contains(&format!("the fixture panics in {entry}")),
            "{message}"
        );
        assert!(message.contains("module_fixture.rs"), "{message}");

        let opened = Runner::open(game(&[("panic", entry)]), TickRate::DEFAULT, Vec::new());
        assert!(
            matches!(opened, Err(OpenError::Fault(GameFault::Panic(_)))),
            "{entry}"
        );
    }
}

/// Asserts that `runner` is paused: nothing runs, `present` leaves the frame and
/// nothing is saved, while the world stays.
fn assert_paused(runner: &mut Runner<ModuleGame>) {
    let tick = runner.tick();
    assert!(runner.fault().is_some());
    assert_eq!(runner.frame(Duration::from_millis(200)), 0);
    runner.step();
    assert_eq!(runner.tick(), tick);
    let mut frame = Frame::default();
    frame.clear_color.g = 0.5;
    let before = frame.clone();
    runner.present(&mut frame);
    assert_eq!(frame, before);
    assert!(runner.save().is_empty());
}

#[test]
fn a_panic_in_a_tick_pauses_the_game_and_keeps_what_it_wrote() {
    // The first tick among them.
    for at in [0, 5] {
        let mut runner = start(&[("panic", "tick"), ("at", &at.to_string())]);
        // 200 ms owe 6 ticks: those after the failed one do not run.
        assert_eq!(runner.frame(Duration::from_millis(200)), at + 1);
        assert_eq!(runner.tick(), Tick(u64::from(at) + 1));
        assert!(panic_of(runner.fault().expect("paused")).contains("in tick"));
        for x in 0..=i64::from(at) {
            assert_eq!(runner.world().block(WorldPos::new(x, 0, 0)), ONE);
        }
        assert_paused(&mut runner);
    }
}

#[test]
fn a_panic_in_present_pauses_the_game_with_the_last_picture() {
    let mut runner = start(&[("panic", "present"), ("at", "2")]);
    let mut frame = Frame::default();
    runner.step();
    runner.present(&mut frame);
    let last = frame.clone();
    assert_eq!(last.cubes.len(), 1);
    runner.step();
    runner.present(&mut frame);
    assert_eq!(frame, last);
    assert!(panic_of(runner.fault().expect("paused")).contains("in present"));
    assert_paused(&mut runner);
}

#[test]
fn a_panic_as_the_state_is_taken_pauses_the_game() {
    // Every second.
    let mut runner = start(&[("panic", "save"), ("at", "10")]);
    steps(&mut runner, 40);
    assert_eq!(runner.tick(), Tick(30));
    assert!(panic_of(runner.fault().expect("paused")).contains("in save"));
    // The last good state is kept.
    assert_eq!(ticks_in(runner.simulation().last_state()), 0);
    assert_paused(&mut runner);

    // For a save.
    let mut runner = start(&[("panic", "save"), ("at", "1")]);
    runner.step();
    assert!(runner.save().is_empty());
    assert!(runner.fault().is_some());
    assert_paused(&mut runner);
}

/// The files of a save of a hosted game that ran `ticks` ticks.
fn saved(ticks: u32) -> Vec<(String, Vec<u8>)> {
    let mut runner = start(&[]);
    steps(&mut runner, ticks);
    files(&mut runner)
}

#[test]
fn a_save_of_a_hosted_game_opens_hosted_and_linked() {
    let files = saved(40);
    let hosted = Runner::open(game(&[]), TickRate::DEFAULT, files.clone()).expect("it opens");
    assert_eq!(ticks_in(hosted.simulation().last_state()), 40);
    assert_eq!(hosted.world().block(WorldPos::new(39, 0, 0)), ONE);

    let mut linked = Runner::open(
        fixture::create(&Options::new()),
        TickRate::DEFAULT,
        files.clone(),
    )
    .expect("it opens");
    let mut frame = Frame::default();
    linked.step();
    linked.present(&mut frame);
    assert!((frame.cubes[0].center.x - 41.0).abs() < f32::EPSILON);
}

#[test]
fn a_hosted_game_that_cannot_take_its_state_back_does_not_open() {
    let files = saved(3);
    let open = |pairs: &[(&str, &str)]| {
        Runner::open(game(pairs), TickRate::DEFAULT, files.clone()).expect_err("it does not open")
    };
    assert_eq!(
        open(&[("refuse", "restore")]),
        OpenError::Game(RestoreError("the fixture refuses".to_owned()))
    );
    let OpenError::Fault(fault) = open(&[("panic", "restore")]) else {
        panic!("a fault");
    };
    assert!(panic_of(&fault).contains("in restore"));
}

#[test]
fn a_declaration_the_engine_refuses_is_the_error_a_linked_game_gets() {
    let refused = SetupError::DuplicateName("fixture:jump".to_owned());
    let fault =
        Runner::new(game(&[("refuse", "init")]), TickRate::DEFAULT).expect_err("the start fails");
    assert_eq!(fault, GameFault::Setup(refused.clone()));
    let opened = Runner::open(game(&[("refuse", "init")]), TickRate::DEFAULT, Vec::new());
    assert_eq!(
        opened.expect_err("it does not open"),
        OpenError::Setup(refused)
    );
}

/// A module in the text format, with what the tests vary.
struct Text {
    abi: u32,
    imports: &'static str,
    /// What `hive_init` replies.
    declared: Vec<u8>,
    /// Run by `hive_init` before it replies.
    init: &'static str,
    /// The body of `hive_present`, which leaves the reply's length.
    present: &'static str,
    /// The body of `hive_tick`, which leaves the reply's length.
    tick: &'static str,
    /// The bytes at 8192, for the request of an import.
    request: Vec<u8>,
}

impl Default for Text {
    fn default() -> Self {
        let mut declared = Vec::new();
        Ok::<_, SetupError>(Declarations::default()).encode(&mut declared);
        Self {
            abi: ABI,
            imports: "",
            declared,
            init: "",
            present: "(i32.const 0)",
            tick: "(i32.const 0)",
            request: Vec::new(),
        }
    }
}

impl Text {
    /// The buffer is at 1024, and the reply of `hive_init` is copied into it
    /// from 4096, since the engine writes the request over it.
    fn compile(&self) -> Module {
        let escaped = |bytes: &[u8]| {
            let mut data = String::new();
            for byte in bytes {
                write!(data, "\\{byte:02x}").expect("a string takes any text");
            }
            data
        };
        let (data, request) = (escaped(&self.declared), escaped(&self.request));
        let Self {
            abi,
            imports,
            init,
            tick,
            present,
            ..
        } = self;
        let len = self.declared.len();
        // Pages of 64 KiB: one, or as many as a long reply at 4096 needs.
        let pages = (4096 + len).div_ceil(65_536);
        let text = format!(
            r#"(module
                {imports}
                (memory (export "memory") {pages})
                (data (i32.const 4096) "{data}")
                (data (i32.const 8192) "{request}")
                (func (export "hive_abi") (result i32) (i32.const {abi}))
                (func (export "hive_buffer") (param i32) (result i32) (i32.const 1024))
                (func (export "hive_init") (param i32) (result i32)
                    {init}
                    (memory.copy (i32.const 1024) (i32.const 4096) (i32.const {len}))
                    (i32.const {len}))
                (func (export "hive_tick") (param i32) (result i32) {tick})
                (func (export "hive_present") (param i32) (result i32) {present})
                (func (export "hive_save") (param i32) (result i32) (i32.const 0)))"#
        );
        Module::compile(text.as_bytes()).expect("the text compiles")
    }

    fn start(&self) -> Result<Runner<ModuleGame>, GameFault> {
        let game = ModuleGame::new(&self.compile(), Options::new()).expect("it instantiates");
        Runner::new(game, TickRate::DEFAULT)
    }

    /// The fault of its first tick.
    fn tick_fault(&self) -> GameFault {
        let mut runner = self.start().expect("it starts");
        runner.step();
        runner.fault().expect("paused").clone()
    }
}

const BLOCK: &str = r#"(import "hive" "block"
    (func $block (param i32 i32 i32 i32) (result i32)))"#;

#[test]
fn bytes_that_are_not_webassembly_do_not_compile() {
    for bytes in [&b"not a module"[..], &[0, 97, 115, 109, 9, 9, 9, 9], &[]] {
        assert!(matches!(
            Module::compile(bytes),
            Err(ModuleError::Invalid(_))
        ));
    }
}

#[test]
fn a_module_that_asks_for_an_import_the_engine_lacks_is_not_instantiated() {
    let module = Text {
        imports: r#"(import "hive" "teleport" (func (param i32 i32 i32 i32) (result i32)))"#,
        ..Text::default()
    }
    .compile();
    let error = ModuleGame::new(&module, Options::new()).expect_err("refused");
    assert_eq!(
        error,
        ModuleError::MissingImport {
            module: "hive".to_owned(),
            name: "teleport".to_owned()
        }
    );
}

#[test]
fn a_module_without_the_import_of_an_order_still_runs() {
    // Every module in the text format is one: it imports what it names alone,
    // as a module built before the operation was added does.
    let mut runner = Text {
        imports: BLOCK,
        tick: "(drop (call $block (i32.const 8192) (i32.const 24) (i32.const 64) (i32.const 2)))
               (i32.const 0)",
        request: vec![0; 24],
        ..Text::default()
    }
    .start()
    .expect("it starts");
    runner.step();
    assert_eq!(runner.fault(), None);
}

#[test]
fn a_module_of_another_abi_or_without_an_export_does_not_start() {
    let other = Text {
        abi: ABI + 1,
        ..Text::default()
    };
    let fault = other.start().expect_err("refused");
    assert_eq!(fault, GameFault::Abi(ABI + 1));
    assert!(fault.to_string().contains(&(ABI + 1).to_string()));

    let empty = Module::compile(
        br#"(module (memory (export "memory") 1)
            (func (export "hive_buffer") (param i32) (result i32) (i32.const 0)))"#,
    )
    .expect("the text compiles");
    let game = ModuleGame::new(&empty, Options::new()).expect("it instantiates");
    assert_eq!(
        Runner::new(game, TickRate::DEFAULT).expect_err("refused"),
        GameFault::Module(ModuleError::MissingExport("hive_abi".to_owned()))
    );
}

#[test]
fn declarations_that_do_not_decode_or_are_refused_stop_the_start() {
    let garbage = Text {
        declared: vec![7],
        ..Text::default()
    };
    assert!(matches!(garbage.start(), Err(GameFault::Reply(_))));

    // A face with a texture id that was not declared.
    let declared = Declarations {
        blocks: vec![BlockDef {
            textures: Some(BlockTextures::all(TextureId::new(9))),
            ..BlockDef::new("test:stone")
        }],
        ..Declarations::default()
    };
    let mut bytes = Vec::new();
    Ok::<_, SetupError>(declared).encode(&mut bytes);
    let unknown = Text {
        declared: bytes,
        ..Text::default()
    };
    assert_eq!(
        unknown.start().expect_err("refused"),
        GameFault::Setup(SetupError::UnknownTexture("test:stone".to_owned()))
    );
}

/// A biome all of `block`.
fn biome(name: &str, block: BlockId) -> BiomeDef {
    BiomeDef {
        name: name.to_owned(),
        color: Color::default(),
        climate: Climate {
            temperature: 0.5,
            humidity: 0.5,
        },
        land: TerrainDef {
            base_height: 1.0,
            amplitude: 0.0,
            wavelength: 64.0,
            octaves: 1,
            roughness: 0.5,
            soil_depth: 1,
            surface: block,
            soil: block,
            rock: block,
        },
        high: None,
    }
}

#[test]
fn a_list_of_biomes_a_setup_refuses_stops_the_start() {
    let name = |name: &str| name.to_owned();
    let mut unknown_high = biome("test:a", ONE);
    unknown_high.high = Some(HighGround {
        from: 0.0,
        surface: ONE,
        soil: BlockId::new(9),
    });
    let many = (0..257)
        .map(|i| biome(&format!("test:b{i}"), ONE))
        .collect();
    for (biomes, error) in [
        (
            vec![biome("test:a", ONE), biome("test:a", ONE)],
            SetupError::DuplicateName(name("test:a")),
        ),
        (
            vec![biome("plains", ONE)],
            SetupError::InvalidName(name("plains")),
        ),
        (
            vec![biome("hive:plains", ONE)],
            SetupError::ReservedNamespace(name("hive:plains")),
        ),
        (many, SetupError::TooManyBiomes),
        (
            vec![biome("test:a", BlockId::new(2))],
            SetupError::UnknownBlock(name("test:a")),
        ),
        (vec![unknown_high], SetupError::UnknownBlock(name("test:a"))),
    ] {
        let declared = Declarations {
            blocks: vec![BlockDef::new("test:stone")],
            biomes,
            ..Declarations::default()
        };
        let mut bytes = Vec::new();
        Ok::<_, SetupError>(declared).encode(&mut bytes);
        let module = Text {
            declared: bytes,
            ..Text::default()
        };
        assert_eq!(
            module.start().expect_err("refused"),
            GameFault::Setup(error)
        );
    }
}

/// A name too long to be saved is a mistake in the declarations, not a panic
/// later on (issue 59).
#[test]
fn a_module_with_a_name_of_65520_bytes_gets_a_setup_error() {
    let long = format!("test:{}", "a".repeat(65_515));
    let blocks = Declarations {
        blocks: vec![BlockDef::new(long.clone())],
        ..Declarations::default()
    };
    let biomes = Declarations {
        blocks: vec![BlockDef::new("test:stone")],
        biomes: vec![biome(&long, ONE)],
        ..Declarations::default()
    };
    for declared in [blocks, biomes] {
        let mut bytes = Vec::new();
        Ok::<_, SetupError>(declared).encode(&mut bytes);
        let module = Text {
            declared: bytes,
            ..Text::default()
        };
        assert_eq!(
            module.start().expect_err("refused"),
            GameFault::Setup(SetupError::InvalidName(long.clone()))
        );
    }
}

/// A tree all of `block`, in no biome but `test:a`.
fn tree(name: &str, block: BlockId) -> TreeDef {
    TreeDef {
        name: name.to_owned(),
        trunk: block,
        height: [3, 5],
        crown: None,
        spacing: 4,
        on: Vec::new(),
        grows: vec![Growth {
            biome: "test:a".to_owned(),
            density: 1.0,
        }],
    }
}

#[test]
fn a_list_of_trees_a_setup_refuses_stops_the_start() {
    let name = |name: &str| name.to_owned();
    let many = (0..257).map(|i| tree(&format!("test:t{i}"), ONE)).collect();
    let mut large = tree("test:t", ONE);
    large.on = vec![ONE; 17];
    let mut bad_biome = tree("test:t", ONE);
    bad_biome.grows[0].biome = name("plains");
    let mut leaves = tree("test:t", ONE);
    leaves.crown = Some(Crown {
        leaves: BlockId::new(9),
        shape: CrownShape::Cone {
            radius: 2,
            height: 3,
        },
    });
    for (trees, error) in [
        (
            vec![tree("test:t", ONE), tree("test:t", ONE)],
            SetupError::DuplicateName(name("test:t")),
        ),
        (vec![tree("oak", ONE)], SetupError::InvalidName(name("oak"))),
        (
            vec![tree("hive:oak", ONE)],
            SetupError::ReservedNamespace(name("hive:oak")),
        ),
        (many, SetupError::TooManyTrees),
        (vec![large], SetupError::TreeTooLarge(name("test:t"))),
        (
            vec![tree("test:t", BlockId::AIR)],
            SetupError::UnknownBlock(name("test:t")),
        ),
        (vec![leaves], SetupError::UnknownBlock(name("test:t"))),
        (vec![bad_biome], SetupError::InvalidName(name("plains"))),
    ] {
        let declared = Declarations {
            blocks: vec![BlockDef::new("test:stone")],
            trees,
            ..Declarations::default()
        };
        let mut bytes = Vec::new();
        Ok::<_, SetupError>(declared).encode(&mut bytes);
        let module = Text {
            declared: bytes,
            ..Text::default()
        };
        assert_eq!(
            module.start().expect_err("refused"),
            GameFault::Setup(error)
        );
    }
}

/// The options of a fixture whose terrain is two biomes of the stone.
const BIOMES: &[(&str, &str)] = &[
    ("terrain", "fixture:stone"),
    ("land", "biomes"),
    ("biomes", "fixture:low=-4,fixture:high=8"),
];

#[test]
fn a_hosted_game_and_a_linked_one_give_the_same_world_of_biomes() {
    let mut hosted = start(BIOMES);
    let mut linked = Runner::with_jobs(
        fixture::create(&options(BIOMES)),
        TickRate::DEFAULT,
        Jobs::inline(),
    )
    .expect("the game starts");
    for steps_of in [1, 39] {
        steps(&mut hosted, steps_of);
        steps(&mut linked, steps_of);
        hosted.finish_loading();
        linked.finish_loading();
    }
    assert_eq!(hosted.fault(), None);
    let (mut air, mut stone) = (0, 0);
    for x in -32..32 {
        for z in -32..32 {
            for y in -8..12 {
                let at = WorldPos::new(x, y, z);
                let block = hosted.world().block(at);
                assert_eq!(block, linked.world().block(at), "{at:?}");
                air += u32::from(block == BlockId::AIR);
                stone += u32::from(block == ONE);
            }
        }
    }
    // Ground of both heights.
    assert!(air > 0 && stone > 0);
    assert_eq!(files(&mut hosted), files(&mut linked));
}

#[test]
fn a_save_of_a_world_of_biomes_opens_with_its_edits() {
    let pairs = [BIOMES[0], BIOMES[1], ("biomes", "fixture:low=-4")];
    let mut runner = start(&pairs);
    runner.step();
    runner.finish_loading();
    steps(&mut runner, 3);
    let files = files(&mut runner);
    // Written above the ground, so only the edit has it.
    let written = WorldPos::new(1, 0, 0);
    let open = |pairs: &[(&str, &str)]| {
        let mut runner =
            Runner::open(game(pairs), TickRate::DEFAULT, files.clone()).expect("it opens");
        runner.step();
        runner.finish_loading();
        assert_eq!(runner.fault(), None);
        runner
    };
    let runner = open(&pairs);
    assert_eq!(runner.world().block(written), ONE);
    assert_eq!(runner.world().block(WorldPos::new(1, 0, 1)), BlockId::AIR);
    assert_eq!(runner.world().block(WorldPos::new(5, -10, 5)), ONE);
    // Other biomes are another terrain, without the edit.
    let other = [BIOMES[0], BIOMES[1], ("biomes", "fixture:low=-5")];
    assert_eq!(open(&other).world().block(written), BlockId::AIR);
}

/// Biomes with the fixture's tree, whose crowns cross the borders of chunks,
/// and no writes of the fixture's own.
const FOREST: &[(&str, &str)] = &[
    ("terrain", "fixture:stone"),
    ("land", "biomes"),
    ("biomes", "fixture:low=-4,fixture:high=8"),
    ("blocks", "fixture:stone,fixture:wood,fixture:leaves"),
    ("tree", "4"),
    ("calls", "0"),
];

/// The ids of the trunk and the leaves of the fixture's tree.
const WOOD: BlockId = BlockId::new(2);
const LEAVES: BlockId = BlockId::new(3);

/// Every block of the fixture's tree in the box its stream loads around the
/// origin.
fn tree_blocks<P: Program>(runner: &Runner<P>) -> Vec<(WorldPos, BlockId)> {
    let mut found = Vec::new();
    for x in -32..32 {
        for y in -6..24 {
            for z in -32..32 {
                let at = WorldPos::new(x, y, z);
                let block = runner.world().block(at);
                if block == WOOD || block == LEAVES {
                    found.push((at, block));
                }
            }
        }
    }
    found
}

/// Ticks `runner` until the terrain it asks for has loaded.
fn load<P: Program>(runner: &mut Runner<P>) {
    runner.step();
    runner.finish_loading();
    steps(runner, 3);
    runner.finish_loading();
}

#[test]
fn a_hosted_game_and_a_linked_one_grow_the_same_trees() {
    let mut hosted = start(FOREST);
    let mut linked = Runner::with_jobs(
        fixture::create(&options(FOREST)),
        TickRate::DEFAULT,
        Jobs::inline(),
    )
    .expect("the game starts");
    load(&mut hosted);
    load(&mut linked);
    assert_eq!(hosted.fault(), None);
    let trees = tree_blocks(&hosted);
    assert_eq!(trees, tree_blocks(&linked));
    for kind in [WOOD, LEAVES] {
        assert!(trees.iter().any(|&(_, block)| block == kind), "{kind:?}");
    }
    assert_eq!(files(&mut hosted), files(&mut linked));
}

#[test]
fn an_edit_of_a_tree_across_a_border_survives_a_save() {
    let mut runner = start(FOREST);
    load(&mut runner);
    assert_eq!(runner.fault(), None);
    let leaves: BTreeSet<(i64, i64, i64)> = tree_blocks(&runner)
        .into_iter()
        .filter(|&(_, block)| block == LEAVES)
        .map(|(at, _)| (at.x, at.y, at.z))
        .collect();
    // Two leaves that touch across the border of two chunks.
    let &(_, y, z) = leaves
        .iter()
        .find(|&&(x, y, z)| x == -1 && leaves.contains(&(0, y, z)))
        .expect("a crown crosses x = 0");
    let cut = [WorldPos::new(-1, y, z), WorldPos::new(0, y, z)];
    let chop = format!("-1:{y}:{z};0:{y}:{z}");
    let chopped = [FOREST, &[("chop", chop.as_str())]].concat();

    let mut runner = start(&chopped);
    load(&mut runner);
    for at in cut {
        assert_eq!(runner.world().block(at), BlockId::AIR, "{at:?}");
    }
    let edited = tree_blocks(&runner);
    let files = files(&mut runner);

    // Without the writes, only the save has them.
    let mut runner = Runner::open(game(FOREST), TickRate::DEFAULT, files).expect("it opens");
    load(&mut runner);
    assert_eq!(runner.fault(), None);
    for at in cut {
        assert_eq!(runner.world().block(at), BlockId::AIR, "{at:?}");
    }
    assert_eq!(tree_blocks(&runner), edited);
}

/// Biomes with a sea, of blocks of their own so that each can be told, and no
/// writes of the fixture's own.
const SEA: &[(&str, &str)] = &[
    ("terrain", "fixture:stone"),
    ("land", "biomes"),
    ("biomes", "fixture:low=-4,fixture:high=8"),
    (
        "blocks",
        "fixture:stone,fixture:water,fixture:floor,fixture:beach",
    ),
    ("sea", "0.5"),
    ("calls", "0"),
];

/// The ids of the sea's blocks in [`SEA`].
const WATER: BlockId = BlockId::new(2);
const FLOOR: BlockId = BlockId::new(3);
const BEACH: BlockId = BlockId::new(4);

/// The blocks of the box of 64 around the origin that the sea's level crosses.
fn coast_blocks<P: Program>(runner: &Runner<P>) -> Vec<(WorldPos, BlockId)> {
    let mut found = Vec::new();
    for x in -32..32 {
        for y in -8..12 {
            for z in -32..32 {
                let at = WorldPos::new(x, y, z);
                found.push((at, runner.world().block(at)));
            }
        }
    }
    found
}

#[test]
fn a_hosted_game_and_a_linked_one_give_the_same_world_with_a_sea() {
    let mut hosted = start(SEA);
    let mut linked = Runner::with_jobs(
        fixture::create(&options(SEA)),
        TickRate::DEFAULT,
        Jobs::inline(),
    )
    .expect("the game starts");
    load(&mut hosted);
    load(&mut linked);
    assert_eq!(hosted.fault(), None);
    let blocks = coast_blocks(&hosted);
    assert_eq!(blocks, coast_blocks(&linked));
    for kind in [WATER, FLOOR, BEACH, ONE, BlockId::AIR] {
        assert!(blocks.iter().any(|&(_, block)| block == kind), "{kind:?}");
    }
    assert_eq!(files(&mut hosted), files(&mut linked));
}

#[test]
fn a_sea_of_a_block_the_module_did_not_declare_is_refused() {
    for name in ["water", "floor", "beach"] {
        // A sea that covers nothing is refused as one that covers something.
        for share in ["0.5", "0"] {
            // The later `sea` replaces that of `SEA`.
            let pairs = [SEA, &[("sea", share), ("sea_unknown", name)]].concat();
            let mut runner = start(&pairs);
            load(&mut runner);
            steps(&mut runner, 26);
            assert_eq!(runner.fault(), None);
            // Every tick of the 30 was refused, and nothing was streamed.
            assert_eq!(
                runner.simulation().last_state()[8..],
                30_u64.to_le_bytes(),
                "{name} {share}"
            );
            assert_eq!(runner.world().block(WorldPos::new(0, -10, 0)), BlockId::AIR);
        }
    }
}

#[test]
fn an_edit_of_the_water_survives_a_save() {
    let mut runner = start(SEA);
    load(&mut runner);
    let water = coast_blocks(&runner)
        .into_iter()
        .find(|&(_, block)| block == WATER)
        .map(|(at, _)| at)
        .expect("there is water");
    let chop = format!("{}:{}:{}", water.x, water.y, water.z);
    let chopped = [SEA, &[("chop", chop.as_str())]].concat();

    let mut runner = start(&chopped);
    load(&mut runner);
    assert_eq!(runner.world().block(water), BlockId::AIR);
    let files = files(&mut runner);

    // Without the writes, only the save has it.
    let mut runner = Runner::open(game(SEA), TickRate::DEFAULT, files).expect("it opens");
    load(&mut runner);
    assert_eq!(runner.fault(), None);
    assert_eq!(runner.world().block(water), BlockId::AIR);
}

/// Until stages run in modules (M23a, step 4).
#[test]
fn a_module_that_declares_a_stage_does_not_start() {
    let stage = |name: &str| StageDef {
        name: name.to_owned(),
        version: 1,
        values: Vec::new(),
    };
    let start = |stages| {
        let mut declared = Vec::new();
        let declarations = Declarations {
            stages,
            ..Declarations::default()
        };
        Ok::<_, SetupError>(declarations).encode(&mut declared);
        let module = Text {
            declared,
            ..Text::default()
        };
        module.start().expect_err("refused")
    };
    let fault = start(vec![stage("test:islands")]);
    assert!(
        matches!(&fault, GameFault::Stage { stage, .. } if stage == "test:islands"),
        "{fault:?}"
    );
    // A list a setup refuses is refused before that.
    assert_eq!(
        start(vec![stage("test:a"), stage("test:a")]),
        GameFault::Setup(SetupError::DuplicateName("test:a".to_owned()))
    );
}

#[test]
fn a_chunk_cannot_be_reached_in_a_tick() {
    let module = Text {
        imports: r#"(import "hive" "stage_blocks"
            (func $blocks (param i32 i32 i32 i32) (result i32)))"#,
        tick: "(call $blocks (i32.const 0) (i32.const 0) (i32.const 64) (i32.const 0))",
        ..Text::default()
    };
    let fault = module.tick_fault();
    let GameFault::Module(ModuleError::Import { import, message }) = fault else {
        panic!("an import's refusal: {fault:?}");
    };
    assert_eq!(import, "stage_blocks");
    assert!(message.contains("while a stage runs"), "{message}");
}

#[test]
fn the_world_cannot_be_reached_outside_a_tick() {
    let module = Text {
        imports: BLOCK,
        init: "(drop (call $block (i32.const 0) (i32.const 24) (i32.const 64) (i32.const 2)))",
        ..Text::default()
    };
    let fault = module.start().expect_err("refused");
    let GameFault::Module(ModuleError::Import { import, message }) = fault else {
        panic!("an import's refusal: {fault:?}");
    };
    assert_eq!(import, "block");
    assert!(message.contains("tick"), "{message}");
}

#[test]
fn too_little_room_for_a_reply_is_a_fault_before_the_operation_runs() {
    let declared = Declarations {
        blocks: vec![BlockDef::new("test:stone")],
        ..Declarations::default()
    };
    let mut bytes = Vec::new();
    Ok::<_, SetupError>(declared).encode(&mut bytes);
    let at = WorldPos::new(0, 0, 0);
    let mut request = Vec::new();
    vec![(at, ONE)].encode(&mut request);
    // A tick that writes one block, with `capacity` bytes for the reply.
    let writes = |capacity: usize| {
        let len = request.len();
        let tick = format!(
            "(drop (call $set_blocks (i32.const 8192) (i32.const {len})
                 (i32.const 64) (i32.const {capacity})))
             (i32.const 0)"
        );
        let module = Text {
            imports: r#"(import "hive" "set_blocks"
                (func $set_blocks (param i32 i32 i32 i32) (result i32)))"#,
            declared: bytes.clone(),
            // Leaked: `Text` takes a static body, and two are leaked at most.
            tick: tick.leak(),
            request: request.clone(),
            ..Text::default()
        };
        let mut runner = module.start().expect("it starts");
        runner.step();
        runner
    };
    let needed = Op::SetBlocks.max_reply();

    let runner = writes(needed);
    assert_eq!(runner.fault(), None);
    assert_eq!(runner.world().block(at), ONE);

    let runner = writes(needed - 1);
    assert_eq!(
        runner.fault(),
        Some(&GameFault::Module(ModuleError::SmallReply {
            import: "set_blocks",
            capacity: needed - 1,
            needed
        }))
    );
    assert_eq!(runner.world().block(at), BlockId::AIR);
}

#[test]
fn bad_bytes_lengths_and_addresses_pause_the_game() {
    // A request one byte long, where a position is 24.
    let request = Text {
        imports: BLOCK,
        tick: "(drop (call $block (i32.const 0) (i32.const 1) (i32.const 64) (i32.const 2)))
               (i32.const 0)",
        ..Text::default()
    };
    assert!(matches!(
        request.tick_fault(),
        GameFault::Module(ModuleError::Import {
            import: "block",
            ..
        })
    ));

    let outside = Text {
        imports: BLOCK,
        tick: "(drop (call $block (i32.const -8) (i32.const 24) (i32.const 64) (i32.const 2)))
               (i32.const 0)",
        ..Text::default()
    };
    assert_eq!(
        outside.tick_fault(),
        GameFault::Module(ModuleError::OutOfBounds)
    );

    let long = Text {
        tick: "(i32.const -1)",
        ..Text::default()
    };
    assert_eq!(
        long.tick_fault(),
        GameFault::Module(ModuleError::OutOfBounds)
    );

    // A tick replies nothing.
    let talkative = Text {
        tick: "(i32.const 3)",
        ..Text::default()
    };
    assert!(matches!(talkative.tick_fault(), GameFault::Reply(_)));

    // A present replies a frame, and this one replies nothing.
    let runner = Text::default().start().expect("it starts");
    runner.present(&mut Frame::default());
    assert!(matches!(runner.fault(), Some(GameFault::Reply(_))));
}

/// What the engine holds of the two settings the fixture asks for.
fn echo<P: Program>(runner: &Runner<P>) -> (f32, f32) {
    let world = runner.world();
    (
        world.setting(Setting::EchoLevel),
        world.setting(Setting::EchoShortest),
    )
}

/// The same when no game asks.
const NO_ECHO_ASKED: (f32, f32) = (
    Setting::EchoLevel.default_value(),
    Setting::EchoShortest.default_value(),
);

/// Runs `runner`, whose fixture asks for a level of 5 on every other tick: the
/// value is clamped, kept by a frame that owes no tick and gone after the next.
fn a_value_lasts_one_tick<P: Program>(runner: &mut Runner<P>) {
    assert_eq!(echo(runner), NO_ECHO_ASKED);
    for _ in 0..2 {
        runner.step();
        // Clamped, and read back so by the game, which asked it as the
        // shortest.
        assert_eq!(echo(runner), (2.0, 2.0));
        assert_eq!(runner.frame(Duration::from_millis(1)), 0);
        assert_eq!(echo(runner), (2.0, 2.0));
        runner.step();
        assert_eq!(echo(runner), NO_ECHO_ASKED);
    }
    assert_eq!(runner.fault(), None);
}

#[test]
fn a_setting_is_clamped_and_lasts_one_tick_linked_and_hosted() {
    let pairs = [("echo", "5")];
    a_value_lasts_one_tick(&mut start(&pairs));
    let mut linked = Runner::with_jobs(
        fixture::create(&options(&pairs)),
        TickRate::DEFAULT,
        Jobs::inline(),
    )
    .expect("the game starts");
    a_value_lasts_one_tick(&mut linked);
}

#[test]
fn a_fault_keeps_the_settings_the_failed_tick_had_set() {
    let mut runner = start(&[("echo", "1.5"), ("panic", "tick"), ("at", "2")]);
    steps(&mut runner, 2);
    assert_eq!(echo(&runner), NO_ECHO_ASKED);
    runner.step();
    assert!(runner.fault().is_some());
    assert_eq!(echo(&runner), (1.5, 1.5));
    assert_paused(&mut runner);
    assert_eq!(echo(&runner), (1.5, 1.5));
}

#[test]
fn a_setting_cannot_be_read_in_present() {
    let module = Text {
        imports: r#"(import "hive" "setting"
            (func $setting (param i32 i32 i32 i32) (result i32)))"#,
        present: "(drop (call $setting (i32.const 8192) (i32.const 1)
                      (i32.const 64) (i32.const 4)))
                  (i32.const 0)",
        request: vec![0],
        ..Text::default()
    };
    let runner = module.start().expect("it starts");
    runner.present(&mut Frame::default());
    let Some(GameFault::Module(ModuleError::Import { import, message })) = runner.fault() else {
        panic!("an import's refusal: {:?}", runner.fault());
    };
    assert_eq!(*import, "setting");
    assert!(message.contains("tick"), "{message}");
}
