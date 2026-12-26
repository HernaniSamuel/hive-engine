//! The sandbox played as a module is the sandbox played linked (ADR 0035): the
//! same script over both, and the same screenshot.

use std::collections::HashSet;

use hive::math::{Vec2, Vec3};
use hive::{
    BlockId, Button, Frame, ModuleGame, ParamId, Program, Runner, SoundPlay, TickRate, WorldPos,
};
use sandbox_game::{Opening, WorldKind, create, options};

use super::Scene;
use super::rebuild::tests::built_module;
use super::tests::{ONE_AT_A_TIME, shoot};

/// Ticks of the script: the M12a plan's "Done when".
const TICKS: u32 = 300;

/// How far around the camera the blocks are compared, in blocks: the reach of
/// the game's editing, 8 m (ADR 0022), and one more.
const AROUND: i64 = 9;

/// What the script leaves to compare after a tick.
struct Played {
    cameras: Vec<Vec3>,
    sounds: Vec<SoundPlay>,
}

fn param<P: Program>(runner: &Runner<P>, name: &str) -> ParamId {
    let index = runner
        .simulation()
        .params()
        .iter()
        .position(|param| param.name == name)
        .unwrap();
    ParamId::new(index as u8)
}

/// The buttons the script holds from one tick to another.
const HELD: [(Button, u32, u32); 4] = [
    (Button::W, 40, 200),
    (Button::Space, 70, 100),
    (Button::D, 120, 160),
    (Button::S, 230, 270),
];

/// The buttons it taps, and at which ticks: breaking, placing and choosing the
/// block placed.
const TAPPED: [(Button, &[u32]); 3] = [
    (Button::MouseLeft, &[45, 80, 130, 175, 215, 250, 285]),
    (Button::Digit3, &[60]),
    (Button::MouseRight, &[55, 110, 150, 195, 225, 265, 295]),
];

/// Walks, jumps, looks down, breaks, places and moves sliders for [`TICKS`]
/// ticks, with every chunk asked for loaded before each tick.
fn play<P: Program>(runner: &mut Runner<P>) -> Played {
    // The smallest view distance: less terrain to generate, and a slider.
    let view = param(runner, "sandbox:view_distance");
    runner.input_param(view, 4.0);
    let walk_speed = param(runner, "sandbox:walk_speed");
    let mut played = Played {
        cameras: Vec::new(),
        sounds: Vec::new(),
    };
    let mut frame = Frame::default();
    for tick in 0..TICKS {
        for (button, from, to) in HELD {
            if tick == from || tick == to {
                runner.input_button(button, tick == from, false);
            }
        }
        for (button, ticks) in TAPPED {
            if ticks.contains(&tick) {
                runner.input_button(button, true, false);
                runner.input_button(button, false, false);
            }
        }
        match tick {
            // Down towards the ground ahead, about 50 degrees at the default
            // sensitivity, then to the side.
            35 => runner.input_look(Vec2::new(0.0, 320.0)),
            140 => runner.input_look(Vec2::new(500.0, 0.0)),
            180 => runner.input_param(walk_speed, 7.0),
            _ => {}
        }
        runner.step();
        assert!(
            runner.fault().is_none(),
            "tick {tick}: {:?}",
            runner.fault()
        );
        runner.finish_loading();
        runner.present(&mut frame);
        played.cameras.push(frame.camera.position);
        runner.take_sounds(&mut played.sounds);
    }
    played
}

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

    let want = play(&mut linked);
    let got = play(&mut hosted);

    for (tick, (want, got)) in want.cameras.iter().zip(&got.cameras).enumerate() {
        assert!(
            want.distance(*got) <= 0.001,
            "tick {tick}: {want} linked, {got} hosted"
        );
    }
    assert_eq!(want.sounds, got.sounds);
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

/// The scene `editing`, whose edits the module makes, is the same picture both
/// ways, but for the few pixels on the edges of faces that a camera off by the
/// last bits of a float moves: the module's `sin` and `atan2` are not the
/// system's. Measured on Windows: 32 pixels of 921 600. A GPU test.
#[test]
fn a_hosted_scene_is_the_linked_one() {
    let scene = Scene::Editing;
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
    // One pixel in a thousand: the outline, a placed block or a hole that is
    // missing or elsewhere takes many times that.
    let pixels = linked.rgba.len() / 4;
    assert!(differing * 1000 <= pixels, "{differing} pixels differ");
}
