//! The script played by the module with a reload in the middle, and what it
//! leaves written as text, every float as its bits: the same text in Node and
//! on wasmtime says they agree bit for bit. Whoever includes this file has
//! `script` (`mod.rs` beside it) as a module next to it.

use std::fmt::Write as _;

use hive::{Module, ModuleGame, Runner, SaveFile, TickRate};
use sandbox_game::{Opening, WorldKind, options};

use super::script::{Played, play};

/// The tick before which the module is reloaded: the middle of the script.
pub(crate) const RELOAD_AT: u32 = 150;

/// The terrain of `module`, as the window starts it.
///
/// # Panics
///
/// If the module does not start.
pub(crate) fn hosted(module: &Module) -> Runner<ModuleGame> {
    let asked = options(WorldKind::Terrain, Opening::Window);
    let game = ModuleGame::new(module, asked).expect("the module starts");
    Runner::new(game, TickRate::DEFAULT).expect("the game starts")
}

/// Plays the script, reloading `module` before the tick [`RELOAD_AT`], and
/// saves at the end.
///
/// # Panics
///
/// If the module does not start or reload, or faults.
pub(crate) fn record(module: &Module) -> (Played, Vec<SaveFile>) {
    let mut runner = hosted(module);
    let played = play(&mut runner, |runner, tick| {
        if tick == RELOAD_AT {
            runner.reload(module).expect("the module reloads");
        }
        runner.step();
    });
    let files = runner.save();
    (played, files)
}

/// One line per camera, per sound, per tick's settings and per file of the
/// save.
pub(crate) fn text(played: &Played, files: &[SaveFile]) -> String {
    let mut text = String::new();
    // Writing to a `String` cannot fail.
    for (tick, camera) in played.cameras.iter().enumerate() {
        let [x, y, z] = camera.to_array().map(f32::to_bits);
        let _ = writeln!(text, "camera {tick}: {x:08x} {y:08x} {z:08x}");
    }
    for (tick, sound) in &played.sounds {
        let [x, y, z] = sound.position.to_array().map(f32::to_bits);
        let _ = writeln!(
            text,
            "sound {tick}: {} at {x:08x} {y:08x} {z:08x} volume {:08x} pitch {:08x}",
            sound.sound.index(),
            sound.volume.to_bits(),
            sound.pitch.to_bits(),
        );
    }
    for (tick, settings) in played.settings.iter().enumerate() {
        let _ = write!(text, "settings {tick}:");
        for value in settings {
            let _ = write!(text, " {:08x}", value.to_bits());
        }
        text.push('\n');
    }
    for file in files {
        let _ = write!(text, "file {}: ", file.name);
        for byte in file.parts.iter().flat_map(|part| part.iter()) {
            let _ = write!(text, "{byte:02x}");
        }
        text.push('\n');
    }
    text
}
