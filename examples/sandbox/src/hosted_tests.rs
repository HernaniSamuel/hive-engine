//! The sandbox played as a module is the sandbox played linked (ADR 0035): the
//! same script over both, and the same screenshot. And the module hosted in the
//! browser's engine plays as hosted on wasmtime (ADR 0037): the script of
//! `examples/sandbox-game/tests/script`, run there by the example
//! `play_module`.

use std::collections::HashSet;
use std::fs;
use std::io::Write as _;

use hive::math::{EulerRot, Quat, Vec2, Vec3};
use hive::{
    BlockId, Button, Camera, Frame, Module, ModuleGame, PresentInput, Runner, TickRate, WorldPos,
};
use sandbox_game::{Opening, WorldKind, create, options};

use super::Scene;
use super::rebuild::tests::{built_module, built_module_file, target_dir};
use super::tests::{ONE_AT_A_TIME, shoot};

#[path = "../../../scripts/node_example.rs"]
mod node_example;
#[path = "../../sandbox-game/tests/script/mod.rs"]
mod script;
#[path = "../../sandbox-game/tests/script/transcript.rs"]
mod transcript;

use script::{param, play};

/// How far around the camera the blocks are compared, in blocks: the reach of
/// the game's editing, 8 m (ADR 0022), and one more.
const AROUND: i64 = 9;

/// The blocks within [`AROUND`] of any of `cameras`.
fn reached(cameras: &[Vec3]) -> HashSet<(i64, i64, i64)> {
    let mut reached = HashSet::new();
    let mut last = None;
    for camera in cameras {
        let at = camera.floor();
        let at = (at.x as i64, at.y as i64, at.z as i64);
        if last == Some(at) {
            continue;
        }
        last = Some(at);
        for x in at.0 - AROUND..=at.0 + AROUND {
            for y in at.1 - AROUND..=at.1 + AROUND {
                for z in at.2 - AROUND..=at.2 + AROUND {
                    reached.insert((x, y, z));
                }
            }
        }
    }
    reached
}

#[test]
fn the_game_hosted_plays_as_the_game_linked() {
    let rate = TickRate::DEFAULT;
    let asked = options(WorldKind::Terrain, Opening::Window);
    let mut linked = Runner::new(create(&asked), rate).unwrap();
    let hosted = ModuleGame::new(&built_module(), asked).unwrap();
    let mut hosted = Runner::new(hosted, rate).unwrap();

    let want = play(&mut linked, |runner, _| runner.step());
    let got = play(&mut hosted, |runner, _| runner.step());

    for (tick, (want, got)) in want.cameras.iter().zip(&got.cameras).enumerate() {
        assert!(
            want.distance(*got) <= 0.001,
            "tick {tick}: {want} linked, {got} hosted"
        );
    }
    assert_eq!(want.sounds, got.sounds);
    assert_eq!(want.settings, got.settings);
    let mut edited = 0;
    let untouched = Runner::new(create(&options(WorldKind::Terrain, Opening::Window)), rate);
    let mut untouched = untouched.unwrap();
    let view = param(&untouched, "sandbox:view_distance");
    untouched.input_param(view, 4.0);
    // The same terrain around the same places, without a hand on it.
    untouched.step();
    untouched.finish_loading();
    for (x, y, z) in reached(&want.cameras) {
        let pos = WorldPos::new(x, y, z);
        let block: BlockId = linked.world().block(pos);
        assert_eq!(block, hosted.world().block(pos), "at {pos:?}");
        assert_eq!(
            linked.world().is_loaded(pos),
            hosted.world().is_loaded(pos),
            "at {pos:?}"
        );
        if untouched.world().is_loaded(pos) && untouched.world().block(pos) != block {
            edited += 1;
        }
    }

    // The script did what it is here to compare.
    assert!(edited >= 4, "only {edited} blocks changed");
    assert!(want.sounds.len() >= 10, "{} sounds", want.sounds.len());
    let start = want.cameras[30];
    let highest = want.cameras.iter().map(|c| c.y).fold(f32::MIN, f32::max);
    let farthest = want
        .cameras
        .iter()
        .map(|c| Vec2::new(c.x - start.x, c.z - start.z).length())
        .fold(0.0, f32::max);
    assert!(farthest > 5.0, "walked {farthest} m from {start}");
    assert!(highest > start.y + 0.8, "from {start} up to {highest}");
}

/// From a village to beyond the border of its cell, which a road crosses, the
/// module makes every block the linked game does: its map, its shape of the
/// ground and its huts.
#[test]
fn the_villages_hosted_are_the_villages_linked() {
    let asked = options(WorldKind::Biomes, Opening::View)
        .with("view_distance", "7")
        // Between the village at (708, 366) and that at (926, 846).
        .with("view", "800,75,512,0,0");
    let mut linked = Runner::new(create(&asked), TickRate::DEFAULT).unwrap();
    let hosted = ModuleGame::new(&built_module(), asked).unwrap();
    let mut hosted = Runner::new(hosted, TickRate::DEFAULT).unwrap();
    linked.step();
    linked.finish_loading();
    hosted.step();
    hosted.finish_loading();
    assert!(hosted.fault().is_none());
    // The first village whole, and the road from it beyond the border at z = 512.
    for x in 660..940 {
        for z in 340..690 {
            for y in 50..90 {
                let pos = WorldPos::new(x, y, z);
                assert!(linked.world().is_loaded(pos), "{pos:?}");
                let block = linked.world().block(pos);
                assert_eq!(block, hosted.world().block(pos), "at {pos:?}");
            }
        }
    }
    // There is a hut: the air over its floor, and its roof over that.
    let hut = |y| linked.world().block(WorldPos::new(708, y, 366 - 14));
    assert_eq!([71, 74, 76].map(hut), [BlockId::AIR; 3]);
    assert!(hut(70) != BlockId::AIR && hut(75) != BlockId::AIR, "no hut");
}

/// The camera `present` builds, at the latest tick.
fn camera_of(runner: &Runner<ModuleGame>) -> Camera {
    let mut frame = Frame::default();
    let input = PresentInput {
        alpha: 1.0,
        ..PresentInput::default()
    };
    runner.simulation().present(&input, &mut frame);
    frame.camera
}

/// The camera is where `text` says, bit for bit, and looks as it says.
#[track_caller]
fn assert_views(camera: Camera, text: &str) {
    let numbers: Vec<f32> = text.split(',').map(|n| n.parse().unwrap()).collect();
    let want = [numbers[0], numbers[1], numbers[2]].map(f32::to_bits);
    assert_eq!(camera.position.to_array().map(f32::to_bits), want);
    let asked = Quat::from_euler(EulerRot::YXZ, numbers[3], numbers[4], 0.0);
    // `q` and `-q` are one rotation.
    assert!(
        camera.rotation.abs_diff_eq(asked, 1e-5) || camera.rotation.abs_diff_eq(-asked, 1e-5),
        "{:?}, asked {text}",
        camera.rotation
    );
}

/// The option `view` crosses to the module: in every world and opening that
/// takes it, and over what a save restored, the hosted camera starts there; a
/// reload after moving away leaves it where it went.
#[test]
fn a_hosted_game_starts_from_the_view_given() {
    const VIEW: &str = "12.5,40.3,-3.7,-2.5,-0.3";
    let module = built_module();
    let open = |world, opening, files| {
        let asked = options(world, opening).with("view", VIEW);
        let game = ModuleGame::new(&module, asked).unwrap();
        Runner::open(game, TickRate::DEFAULT, files).unwrap()
    };
    for world in [WorldKind::Terrain, WorldKind::Shapes, WorldKind::Rooms] {
        for opening in [
            Opening::View,
            Opening::Window,
            Opening::Mountains,
            Opening::Collision,
            Opening::Blast,
            Opening::Forest,
            Opening::Coast,
            Opening::Islands,
            Opening::Village,
        ] {
            let mut runner = open(world, opening, Vec::new());
            assert_views(camera_of(&runner), VIEW);
            runner.step();
            assert_views(camera_of(&runner), VIEW);
        }

        // A save made at the world's own start.
        let plain = ModuleGame::new(&module, options(world, Opening::Window)).unwrap();
        let mut plain = Runner::new(plain, TickRate::DEFAULT).unwrap();
        plain.step();
        let files = plain
            .save()
            .into_iter()
            .map(|file| {
                let bytes = file.parts.iter().flat_map(|part| part.to_vec()).collect();
                (file.name, bytes)
            })
            .collect();
        let mut runner = open(world, Opening::Window, files);
        runner.step();
        assert_views(camera_of(&runner), VIEW);
    }

    let mut runner = open(WorldKind::Shapes, Opening::View, Vec::new());
    runner.step();
    runner.input_button(Button::W, true, false);
    for _ in 0..10 {
        runner.step();
    }
    runner.input_button(Button::W, false, false);
    runner.step();
    let away = camera_of(&runner).position;
    runner.reload(&module).unwrap();
    assert_eq!(camera_of(&runner).position, away);
    runner.step();
    assert_eq!(camera_of(&runner).position, away);
}

/// Runs `export` of the example `play_module` in Node over the module's file.
fn in_node(export: &str, release: bool) -> String {
    let module = built_module_file(release);
    let example = node_example::Example {
        package: "sandbox-game",
        name: "play_module",
        export,
        release,
        default_features: true,
        prelude: None,
        files: &[&module],
    };
    // Where `CARGO_TARGET_TMPDIR` points, which unit tests are not told.
    node_example::run(&example, &target_dir().join("tmp"))
}

/// The same module, script and reload on wasmtime and in Node give the same
/// camera positions, sounds, settings asked for and save files, bit for bit:
/// the engine's own math agrees too.
#[test]
fn the_module_plays_in_node_as_on_wasmtime() {
    let module = fs::read(built_module_file(false)).unwrap();
    let (played, files) = transcript::record(&Module::compile(&module).unwrap());

    // The script did what it is here to compare, and the reload kept the game:
    // the player went on from where it was.
    assert!(played.sounds.len() >= 10, "{} sounds", played.sounds.len());
    // The echo moved: the first setting is the echo's level.
    let levels: HashSet<u32> = played.settings.iter().map(|s| s[0].to_bits()).collect();
    assert!(levels.len() >= 5, "{} levels of the echo", levels.len());
    assert!(
        files.iter().any(|file| file.name.starts_with("region.")),
        "no edit was saved: {files:?}"
    );
    let at = transcript::RELOAD_AT as usize;
    let (before, after) = (played.cameras[at - 1], played.cameras[at]);
    assert!(before.distance(after) < 1.0, "{before} then {after}");

    let want = transcript::text(&played, &files);
    let got = in_node("run", false);
    for (line, (want, got)) in want.lines().zip(got.lines()).enumerate() {
        // Without the whole of a line that holds a file of the save.
        assert!(
            want == got,
            "line {line} differs:\n  wasmtime {want:.200}\n  Node     {got:.200}"
        );
    }
    assert_eq!(want.lines().count(), got.lines().count());
}

/// The M12b plan's "Done when" for times and memory, with the engine and the
/// module in release, in Node: the example asserts the limits.
#[test]
#[ignore = "measures: cargo test -p sandbox -- --ignored --nocapture node_times"]
fn node_times() {
    let printed = in_node("times", true);
    write!(std::io::stdout(), "{printed}").unwrap();
}

/// The scene `editing`, whose edits the module makes, `sky`, whose sky the
/// module asks for, `biomes`, whose biomes the module declares, `forest`,
/// whose trees it declares, `coast`, whose sea it asks for, and `islands` and
/// `village`, which its own stages make, are the same pictures both ways, but for
/// the few pixels on the edges of faces that a camera off by the last bits of a
/// float moves: the module's `sin` and `atan2` are not the system's. Measured on Windows: 32
/// pixels of 921 600 of `editing`. A GPU test.
#[test]
fn a_hosted_scene_is_the_linked_one() {
    for scene in [
        Scene::Editing,
        Scene::Sky,
        Scene::Biomes,
        Scene::Forest,
        Scene::Coast,
        Scene::Islands,
        Scene::Village,
    ] {
        let linked = shoot(scene);
        let _turn = ONE_AT_A_TIME
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let hosted = ModuleGame::new(&built_module(), scene.options()).unwrap();
        let hosted = hive::screenshot(hosted, &scene.spec()).unwrap();
        assert_eq!((hosted.width, hosted.height), (linked.width, linked.height));
        let differing = linked
            .rgba
            .chunks_exact(4)
            .zip(hosted.rgba.chunks_exact(4))
            .filter(|(a, b)| a != b)
            .count();
        // One pixel in a thousand: the outline, a placed block, a hole or a
        // black hole that is missing or elsewhere takes many times that.
        let pixels = linked.rgba.len() / 4;
        eprintln!("{}: {differing} pixels differ", scene.name());
        assert!(
            differing * 1000 <= pixels,
            "{}: {differing} pixels differ",
            scene.name()
        );
    }
}
