//! The updates' effect on what the app holds, without a window: the module is
//! the fixture of `hive-api`'s example `module_fixture`, with other options
//! before each swap, which is what new code would declare.

use std::sync::mpsc::{Sender, channel};

use hive_jobs::Jobs;

use super::*;
use crate::module_game::tests::{game, hex, module, options};
use crate::{Image, TickRate};

/// An entry of the fixture's `textures`: a white picture of `side`.
fn texture(name: &str, side: u32) -> String {
    let image = Image {
        width: side,
        height: side,
        rgba: vec![255; (side * side * 4) as usize],
    };
    format!("{name}={}", hex(&image.to_png().expect("a picture")))
}

/// An entry of the fixture's `sounds`: `samples` samples of silence, as a WAV
/// file of 16-bit PCM, one channel, 48 kHz.
fn sound(name: &str, samples: u32) -> String {
    let data = samples * 2;
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + data).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    for field in [16_u32, 0x0001_0001, 48_000, 96_000, 0x0010_0002] {
        wav.extend(field.to_le_bytes());
    }
    wav.extend(b"data");
    wav.extend(data.to_le_bytes());
    wav.resize(wav.len() + data as usize, 0);
    format!("{name}={}", hex(&wav))
}

/// What the app holds of a hosted game.
struct Rig {
    runner: Runner<ModuleGame>,
    modules: Modules,
    send: Sender<ModuleUpdate>,
    textures: TextureArray,
    audio: Audio,
    /// Whether the last update followed swapped a module.
    swapped: bool,
}

impl Rig {
    fn new(pairs: &[(&str, &str)]) -> Self {
        let runner = Runner::with_jobs(game(pairs), TickRate::DEFAULT, Jobs::inline())
            .expect("the game starts");
        let (send, receive) = channel();
        let textures = textures::decode(runner.textures()).expect("usable textures");
        let clips = audio::decode(runner.sounds()).expect("usable sounds");
        Self {
            runner,
            modules: Modules::new(receive),
            send,
            textures,
            audio: Audio::new(clips),
            swapped: false,
        }
    }

    /// Sends `update` and gives the status once it is followed.
    fn take(&mut self, update: ModuleUpdate) -> GameStatus {
        self.send.send(update).expect("received");
        self.swapped = self.modules.take(
            Instant::now(),
            &mut self.runner,
            &mut self.textures,
            &mut self.audio,
            None,
        );
        self.modules.status().clone()
    }

    /// Sends a module that gets `pairs`.
    fn ready(&mut self, pairs: &[(&str, &str)]) -> GameStatus {
        self.runner.set_options(options(pairs));
        self.take(ModuleUpdate::Ready(module().clone()))
    }

    fn texture_names(&self) -> Vec<&str> {
        let textures = self.runner.simulation().textures();
        textures.iter().map(|texture| &*texture.name).collect()
    }
}

fn failure(status: &GameStatus) -> &str {
    let GameStatus::Failed(why) = status else {
        panic!("not a failure: {status:?}");
    };
    why
}

#[test]
fn building_and_a_failed_build_change_only_the_status() {
    let mut rig = Rig::new(&[("sounds", "")]);
    assert_eq!(*rig.modules.status(), GameStatus::Running);
    assert_eq!(rig.take(ModuleUpdate::Building), GameStatus::Building);
    let status = rig.take(ModuleUpdate::Failed("no semicolon".to_owned()));
    assert_eq!(status, GameStatus::Failed("no semicolon".to_owned()));
    assert!(!rig.swapped, "nothing was swapped");
    assert_eq!(rig.runner.fault(), None);
}

#[test]
fn a_swap_redraws_the_textures_and_takes_the_new_sounds() {
    let small = [texture("fixture:x", 4), texture("fixture:y", 4)].join(",");
    let mut rig = Rig::new(&[("textures", &small), ("sounds", &sound("fixture:s", 4))]);
    assert_eq!((rig.textures.side(), rig.textures.layers()), (4, 2));
    assert_eq!(rig.audio.clip_counts().0, 1);

    // `x` redrawn at 8 and `y` gone, with two sounds.
    let large = texture("fixture:x", 8);
    let sounds = [sound("fixture:s", 4), sound("fixture:t", 8)].join(",");
    let status = rig.ready(&[("textures", &large), ("sounds", &sounds)]);

    assert_eq!(status, GameStatus::Reloaded);
    assert!(rig.swapped, "the frame that holds this is timed");
    assert_eq!(rig.texture_names(), ["fixture:x", "fixture:y"]);
    assert_eq!((rig.textures.side(), rig.textures.layers()), (8, 2));
    assert_eq!(rig.textures.level(0, 0), [255; 8 * 8 * 4]);
    assert_eq!(rig.textures.level(1, 0), [255, 0, 255, 255].repeat(64));
    assert_eq!(rig.audio.clip_counts().0, 2);
}

#[test]
fn a_bad_texture_or_sound_refuses_the_module_and_leaves_all_as_it_was() {
    let small = texture("fixture:x", 4);
    let mut rig = Rig::new(&[("textures", &small), ("sounds", "")]);
    let before = rig.textures.clone();

    let two = [texture("fixture:x", 8), "fixture:bad=00".to_owned()].join(",");
    let status = rig.ready(&[("textures", &two), ("sounds", "")]);
    assert!(failure(&status).contains("fixture:bad"), "{status:?}");
    let status = rig.ready(&[("textures", &small), ("sounds", "fixture:noise=00")]);
    assert!(failure(&status).contains("fixture:noise"), "{status:?}");

    assert_eq!(rig.textures, before);
    assert_eq!(rig.texture_names(), ["fixture:x"]);
    assert!(rig.runner.simulation().sounds().is_empty());
    assert_eq!(rig.audio.clip_counts(), (0, 0));
}

#[test]
fn a_fault_shows_until_something_else_happens_and_a_swap_ends_it() {
    let pairs = [("sounds", ""), ("panic", "tick")];
    let mut rig = Rig::new(&pairs);
    rig.runner.step();
    rig.modules.observe(rig.runner.fault());
    let paused = rig.modules.status().clone();
    assert!(
        matches!(&paused, GameStatus::Paused(why) if why.contains("panics in tick")),
        "{paused:?}"
    );

    // A refused module leaves the game paused, and says why it was refused.
    let status = rig.ready(&[("sounds", ""), ("panic", "init")]);
    assert!(failure(&status).contains("panics in init"), "{status:?}");
    rig.modules.observe(rig.runner.fault());
    assert_eq!(*rig.modules.status(), status);

    assert_eq!(rig.ready(&[("sounds", "")]), GameStatus::Reloaded);
    rig.modules.observe(rig.runner.fault());
    assert_eq!(rig.runner.fault(), None);
    assert_eq!(*rig.modules.status(), GameStatus::Reloaded);

    // A fault of the new one is news again.
    assert_eq!(rig.ready(&pairs), GameStatus::Reloaded);
    rig.runner.step();
    rig.modules.observe(rig.runner.fault());
    assert!(matches!(rig.modules.status(), GameStatus::Paused(_)));
}

#[test]
fn a_refusal_is_not_hidden_by_the_fault_the_old_module_had_saving() {
    // The old module runs until it is asked for its state, by the reload.
    let mut rig = Rig::new(&[("sounds", ""), ("panic", "save"), ("at", "5")]);
    for _ in 0..8 {
        rig.runner.step();
    }
    rig.modules.observe(rig.runner.fault());
    assert_eq!(*rig.modules.status(), GameStatus::Running);

    let status = rig.ready(&[("sounds", ""), ("panic", "init")]);
    rig.modules.observe(rig.runner.fault());

    let fault = rig.runner.fault().expect("paused").to_string();
    assert!(fault.contains("panics in save"), "{fault}");
    assert!(failure(&status).contains("panics in init"), "{status:?}");
    assert_eq!(*rig.modules.status(), status);
}
