//! The stages of hosted games in Web Workers (ADR 0056), in Node: the example
//! `worker_cases`, built for `wasm32`, over the worker threads that `hive-jobs`'
//! shim dresses as the browser's `Worker`. The same games on native say what it
//! is to print.
#![cfg(not(target_arch = "wasm32"))]

use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use hive::{
    BlockDef, Land, Module, ModuleGame, Options, Place, Program, Runner, Setup, SetupError,
    StageDef, StageUse, StreamArea, TickRate, WorldGenDef, WorldPos,
};
use hive_api::wire::{ABI, Wire};
use hive_api::{Op, RestoreError, StageReply};

#[path = "support/fixture.rs"]
mod fixture;
// The fixture is written to be a crate of its own.
#[allow(unreachable_pub)]
#[path = "../../hive-api/examples/module_fixture.rs"]
mod linked;
#[path = "../../../scripts/node_example.rs"]
mod node_example;
mod worker;

use worker::{BALL, FILLED, RADIUS, TRENCH, ball, text, trench};

/// The bytes of `value` as the text format has them in a string.
fn escaped(value: &impl Wire) -> (String, usize) {
    let mut bytes = Vec::new();
    value.encode(&mut bytes);
    let mut text = String::new();
    for byte in &bytes {
        write!(text, "\\{byte:02x}").expect("a string takes any text");
    }
    (text, bytes.len())
}

/// A module whose one stage, over no land, makes every chunk of the block `id`,
/// 1 or 2. Under the same name and version whatever the block: as new code is.
fn filling(id: u16) -> Vec<u8> {
    let mut setup = Setup::new(TickRate::DEFAULT);
    let blocks = ["test:first", "test:second"]
        .map(|name| setup.block(&BlockDef::new(name)).expect("a new name"));
    let stage = setup
        .stage(StageDef {
            name: "test:fill".to_owned(),
            version: 1,
            values: Vec::new(),
            ..StageDef::default()
        })
        .expect("a new name");
    let (declared, declared_len) = escaped(&Ok::<_, SetupError>(setup.into_declarations()));
    let [x, y, z] = FILLED.map(|chunk| chunk * 32);
    let request = (
        WorldGenDef {
            seed: 1,
            land: Land::Empty,
            stages: vec![StageUse {
                stage,
                place: Place::AfterTrees,
                values: Vec::new(),
            }],
        },
        StreamArea {
            center: WorldPos::new(x, y, z),
            radius: RADIUS as u32,
        },
    );
    let (request, request_len) = escaped(&request);
    let (filled, filled_len) = escaped(&StageReply::Filled(blocks[usize::from(id) - 1]));
    let (restored, restored_len) = escaped(&Ok::<(), RestoreError>(()));
    let room = Op::Stream.max_reply();
    // The buffer is at 1024. Each reply is copied there.
    let text = format!(
        r#"(module
            (import "hive" "stream" (func $stream (param i32 i32 i32 i32) (result i32)))
            (memory (export "memory") 1)
            (data (i32.const 4096) "{declared}")
            (data (i32.const 8192) "{request}")
            (data (i32.const 12288) "{filled}")
            (data (i32.const 12800) "{restored}")
            (func $reply (param $at i32) (param $len i32) (result i32)
                (memory.copy (i32.const 1024) (local.get $at) (local.get $len))
                (local.get $len))
            (func (export "hive_abi") (result i32) (i32.const {ABI}))
            (func (export "hive_buffer") (param i32) (result i32) (i32.const 1024))
            (func (export "hive_init") (param i32) (result i32)
                (call $reply (i32.const 4096) (i32.const {declared_len})))
            (func (export "hive_restore") (param i32) (result i32)
                (call $reply (i32.const 12800) (i32.const {restored_len})))
            (func (export "hive_save") (param i32) (result i32) (i32.const 0))
            (func (export "hive_present") (param i32) (result i32) (i32.const 0))
            (func (export "hive_stages") (param i32) (result i32) (i32.const 0))
            (func (export "hive_stage") (param i32) (result i32)
                (call $reply (i32.const 12288) (i32.const {filled_len})))
            (func (export "hive_tick") (param i32) (result i32)
                (drop (call $stream
                    (i32.const 8192) (i32.const {request_len})
                    (i32.const 16384) (i32.const {room})))
                (i32.const 0)))"#
    );
    wat::parse_str(text).expect("the text is WebAssembly")
}

/// The game of the module `wasm`, its world loaded or the game paused.
fn played(wasm: &[u8], options: Options) -> Runner<ModuleGame> {
    let module = Module::compile(wasm).expect("a module");
    let game = ModuleGame::new(&module, options).expect("it instantiates");
    loaded(Runner::new(game, TickRate::DEFAULT).expect("the game starts"))
}

fn loaded<P: Program>(mut runner: Runner<P>) -> Runner<P> {
    runner.step();
    runner.finish_loading();
    runner
}

#[test]
fn the_stages_of_hosted_games_run_in_web_workers() {
    let scratch: &Path = env!("CARGO_TARGET_TMPDIR").as_ref();
    let modules = [
        ("fixture", fixture::wasm()),
        ("first", filling(1)),
        ("second", filling(2)),
    ];
    let files = modules.each_ref().map(|(name, wasm)| {
        let file = scratch.join(format!("worker_cases_{name}.wasm"));
        fs::write(&file, wasm).expect("the scratch directory takes files");
        file
    });
    let output = node_example::run(
        &node_example::Example {
            package: "hive",
            name: "worker_cases",
            export: "run",
            release: false,
            default_features: false,
            prelude: Some(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/worker/page.js").as_ref()),
            files: &files.each_ref().map(AsRef::as_ref),
        },
        scratch,
    );

    let [(_, fixture), _, (_, second)] = &modules;
    let [whole, dug] = [(ball(false), BALL), (trench(), TRENCH)].map(|(options, center)| {
        let hosted = text(&played(fixture, options.clone()), center);
        let game = linked::create(&options);
        let runner = Runner::new(game, TickRate::DEFAULT).expect("the game starts");
        assert_eq!(hosted, text(&loaded(runner), center));
        hosted
    });
    let fault = played(fixture, ball(true));
    let fault = fault.fault().expect("paused").to_string();
    assert!(fault.contains("the fixture panics in stage"), "{fault}");
    let filled = text(&played(second, Options::new()), FILLED);
    let wanted = format!("ball: {whole}\ntrench: {dug}\npanic: {fault}\nreload: {filled}");
    let printed: Vec<&str> = output.lines().collect();
    let (cases, made) = printed.split_first().expect("it prints");
    assert!(
        cases.ends_with("cases of hive-module pass in a worker"),
        "{output}"
    );
    assert_eq!(made.join("\n"), wanted);
    // The land, what the stage made of it, and air: no world is of one block.
    for world in [whole, dug] {
        assert!(!world.contains("[0,") && !world.contains(" 0,") && !world.contains(" 0]"));
    }
}
