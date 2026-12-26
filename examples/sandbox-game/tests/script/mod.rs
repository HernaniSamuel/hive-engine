//! The 300-tick script of the sandbox's "Done when" (M12a): what the player
//! does, played on any [`Program`]. The launcher's tests
//! (`examples/sandbox/src/hosted_tests.rs`) run it on the linked game and on
//! the module, and `examples/play_module.rs` runs it in Node, so it uses
//! `hive` without its `client` feature.

use hive::math::{Vec2, Vec3};
use hive::{Button, Frame, ParamId, Program, Runner, Setting, SoundPlay};

/// Ticks of the script: the M12a plan's "Done when".
const TICKS: u32 = 300;

/// What the script leaves to compare.
pub(crate) struct Played {
    /// Where the camera was after each tick.
    pub(crate) cameras: Vec<Vec3>,
    /// The sounds asked for, each with the tick it was taken after.
    pub(crate) sounds: Vec<(u32, SoundPlay)>,
    /// What each setting of the engine was asked to be after each tick, in the
    /// order of [`Setting::ALL`].
    pub(crate) settings: Vec<[f32; Setting::ALL.len()]>,
}

/// The parameter `name` of the game `runner` runs.
///
/// # Panics
///
/// If the game declares none of that name.
pub(crate) fn param<P: Program>(runner: &Runner<P>, name: &str) -> ParamId {
    let index = runner
        .simulation()
        .params()
        .iter()
        .position(|param| param.name == name)
        .expect("the game declares the parameter");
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
/// ticks, with every chunk asked for loaded before each tick. `step` runs each
/// tick, given its number from 0: it calls [`Runner::step`], and may do more
/// around it.
///
/// # Panics
///
/// If the game is paused by a fault after a tick.
pub(crate) fn play<P: Program>(
    runner: &mut Runner<P>,
    mut step: impl FnMut(&mut Runner<P>, u32),
) -> Played {
    // The smallest view distance: less terrain to generate, and a slider.
    let view = param(runner, "sandbox:view_distance");
    runner.input_param(view, 4.0);
    let walk_speed = param(runner, "sandbox:walk_speed");
    let mut played = Played {
        cameras: Vec::new(),
        sounds: Vec::new(),
        settings: Vec::new(),
    };
    let mut frame = Frame::default();
    let mut sounds = Vec::new();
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
        step(runner, tick);
        assert!(
            runner.fault().is_none(),
            "tick {tick}: {:?}",
            runner.fault()
        );
        played
            .settings
            .push(Setting::ALL.map(|setting| runner.world().setting(setting)));
        runner.finish_loading();
        runner.present(&mut frame);
        played.cameras.push(frame.camera.position);
        runner.take_sounds(&mut sounds);
        played
            .sounds
            .extend(sounds.drain(..).map(|sound| (tick, sound)));
    }
    played
}
