//! Reloading a hosted game (ADR 0036). The module is the same fixture, given
//! other options before each reload, which is what new code would declare.

use hive_world::ChunkPos;
use std::fmt;

use super::*;
use crate::{ParamId, ReloadError, SoundPlay};

const FIRST: &[(&str, &str)] = &[
    ("blocks", "fixture:a@fixture:x,fixture:b@fixture:y"),
    ("textures", "fixture:x,fixture:y"),
    ("terrain", "fixture:b"),
];

/// A block removed, one added, the order changed and another texture for the
/// one that stays; the same for the textures.
const SECOND: &[(&str, &str)] = &[
    ("blocks", "fixture:c@fixture:z,fixture:b@fixture:x"),
    ("textures", "fixture:z,fixture:x"),
    ("terrain", "fixture:b"),
    ("sounds", "fixture:pop,fixture:step"),
];

/// Reloads `runner` with a module that gets `pairs`.
fn reload(runner: &mut Runner<ModuleGame>, pairs: &[(&str, &str)]) -> Result<(), ReloadError> {
    runner.set_options(options(pairs));
    runner.reload(module())
}

fn id(runner: &Runner<ModuleGame>, name: &str) -> BlockId {
    let id = runner.world().inner().registry().id(name).expect("known");
    BlockId::new(id.index() as u16)
}

/// The position and version of every chunk of the world.
fn chunks(runner: &Runner<ModuleGame>) -> Vec<(ChunkPos, u64)> {
    let chunks = runner.world().inner().chunks();
    chunks.map(|(pos, chunk)| (pos, chunk.version())).collect()
}

fn texture_names(runner: &Runner<ModuleGame>) -> Vec<&str> {
    let textures = runner.simulation().textures();
    textures.iter().map(|texture| &*texture.name).collect()
}

/// The cube the fixture presents: where its center says the ticks run, the ticks
/// with the action down and the ids refused are, and its size the parameter.
fn cube(runner: &Runner<ModuleGame>) -> (crate::math::Vec3, f32) {
    let mut frame = Frame::default();
    runner.present(&mut frame);
    (frame.cubes[0].center, frame.cubes[0].size)
}

/// A game of [`FIRST`] with its terrain loaded and `ticks` blocks of `a`
/// written from the second tick on.
fn streamed(ticks: u32) -> Runner<ModuleGame> {
    let mut runner = start(FIRST);
    runner.step();
    runner.finish_loading();
    steps(&mut runner, ticks);
    runner.finish_loading();
    assert_eq!(runner.fault(), None);
    runner
}

#[test]
fn blocks_and_textures_keep_their_ids_and_the_world_stays() {
    let mut runner = streamed(3);
    let (a, b) = (id(&runner, "fixture:a"), id(&runner, "fixture:b"));
    let at = WorldPos::new(1, 0, 0);
    assert_eq!(runner.world().block(at), a);
    let before = chunks(&runner);
    let generated = runner.world().chunks_generated();
    let number = runner.world().registry_number();

    assert_eq!(reload(&mut runner, SECOND), Ok(()));

    assert_eq!(chunks(&runner), before);
    assert!(runner.world().registry_number() > number);
    assert_eq!(id(&runner, "fixture:a"), a);
    assert_eq!(id(&runner, "fixture:b"), b);
    let c = id(&runner, "fixture:c");
    assert_eq!(c, BlockId::new(3));
    assert_eq!(runner.world().block(at), a);

    let registry = runner.world().inner().registry();
    let properties = |name| {
        *registry
            .properties(registry.id(name).expect("known"))
            .expect("known")
    };
    let gone = properties("fixture:a");
    assert_eq!(
        gone.color.map(f32::to_bits),
        [1.0_f32, 0.0, 1.0].map(f32::to_bits)
    );
    assert!(gone.opaque && gone.textures.is_none());
    // `y` keeps its layer though no longer declared, and `z` takes the next.
    assert_eq!(
        texture_names(&runner),
        ["fixture:x", "fixture:y", "fixture:z"]
    );
    let layer = |name| {
        let faces = properties(name).textures.expect("textured").by_face();
        faces[0].index()
    };
    assert_eq!((layer("fixture:b"), layer("fixture:c")), (0, 2));
    let sounds: Vec<&str> = runner
        .simulation()
        .sounds()
        .iter()
        .map(|sound| &*sound.name)
        .collect();
    assert_eq!(sounds, ["fixture:pop", "fixture:step"]);

    // The tick goes on where the old state left it, writing the new first block.
    runner.step();
    runner.finish_loading();
    assert_eq!(runner.fault(), None);
    assert_eq!(runner.tick(), Tick(5));
    assert_eq!(runner.world().block(WorldPos::new(4, 0, 0)), c);
    assert_eq!(runner.world().block(at), a);
    assert_eq!(runner.world().block(WorldPos::new(5, -10, 5)), b);
    assert_eq!(
        runner.world().chunks_generated(),
        generated,
        "no terrain again"
    );

    // Declared again, a block that was gone has its id and its look back.
    assert_eq!(reload(&mut runner, FIRST), Ok(()));
    assert_eq!(id(&runner, "fixture:a"), a);
    assert_eq!(id(&runner, "fixture:c"), c);
    let registry = runner.world().inner().registry();
    let back = registry
        .properties(registry.id("fixture:a").expect("known"))
        .expect("known");
    assert!(back.textures.is_some());
}

#[test]
fn chunks_being_generated_during_a_reload_arrive_with_the_right_blocks() {
    let mut runner = start(FIRST);
    // The stream is asked for and no job has run.
    runner.step();
    assert!(!runner.world().is_loaded(WorldPos::new(5, -10, 5)));
    assert_eq!(reload(&mut runner, SECOND), Ok(()));
    runner.step();
    runner.finish_loading();
    assert_eq!(runner.fault(), None);
    let b = id(&runner, "fixture:b");
    assert_eq!(runner.world().block(WorldPos::new(5, -10, 5)), b);
}

/// What of a game a refused reload must leave alone.
fn everything(runner: &Runner<ModuleGame>) -> impl PartialEq + fmt::Debug + use<> {
    let simulation = runner.simulation();
    (
        runner.world().registry_number(),
        runner.world().block_names(),
        simulation.textures().to_vec(),
        simulation.sounds().to_vec(),
        simulation.params().to_vec(),
        runner.tick(),
        cube(runner),
    )
}

#[test]
fn a_reload_that_fails_leaves_the_old_game_as_it_was() {
    let mut runner = streamed(3);
    let before = everything(&runner);
    let with = |pair: (&'static str, &'static str)| {
        let mut pairs = SECOND.to_vec();
        pairs.push(pair);
        pairs
    };
    for entry in ["create", "init", "restore", "save"] {
        let error = reload(&mut runner, &with(("panic", entry))).expect_err("refused");
        let ReloadError::Fault(fault) = &error else {
            panic!("{entry}: {error:?}");
        };
        assert!(panic_of(fault).contains(&format!("in {entry}")));
        assert!(error.to_string().contains("new module"), "{error}");
        assert_eq!(everything(&runner), before, "{entry}");
    }
    assert_eq!(
        reload(&mut runner, &with(("refuse", "restore"))),
        Err(ReloadError::Game(RestoreError(
            "the fixture refuses".to_owned()
        )))
    );
    assert_eq!(
        reload(&mut runner, &with(("refuse", "init"))),
        Err(ReloadError::Fault(GameFault::Setup(
            SetupError::DuplicateName("fixture:jump".to_owned())
        )))
    );
    // 255 new textures beside the 2 the world has: past the 256 layers.
    let many: Vec<String> = (0..255).map(|i| format!("fixture:t{i}")).collect();
    assert_eq!(
        reload(&mut runner, &[("textures", &many.join(","))]),
        Err(ReloadError::Fault(GameFault::Setup(
            SetupError::TooManyTextures
        )))
    );
    for (text, fault) in [
        (
            Text {
                abi: ABI + 1,
                ..Text::default()
            },
            GameFault::Abi(ABI + 1),
        ),
        (
            Text {
                imports: r#"(import "hive" "teleport"
                    (func (param i32 i32 i32 i32) (result i32)))"#,
                ..Text::default()
            },
            GameFault::Module(ModuleError::MissingImport {
                module: "hive".to_owned(),
                name: "teleport".to_owned(),
            }),
        ),
    ] {
        assert_eq!(
            runner.reload(&text.compile()),
            Err(ReloadError::Fault(fault))
        );
    }
    // Whoever draws may refuse it between the halves.
    runner.set_options(options(SECOND));
    drop(runner.prepare_reload(module()).expect("it starts"));

    assert_eq!(everything(&runner), before);
    assert_eq!(runner.fault(), None);
    runner.step();
    assert_eq!(runner.fault(), None);
    assert_eq!(
        runner.world().block(WorldPos::new(3, 0, 0)),
        id(&runner, "fixture:a")
    );
}

#[test]
fn a_reload_after_a_fault_continues_from_the_last_state() {
    let mut runner = start(&[("panic", "tick"), ("at", "40")]);
    steps(&mut runner, 41);
    assert!(runner.fault().is_some());
    assert_eq!(runner.tick(), Tick(41));

    assert_eq!(reload(&mut runner, &[]), Ok(()));
    assert_eq!(runner.fault(), None);
    assert_eq!(runner.tick(), Tick(41));
    // Taken after 30 ticks; what the game wrote since stays.
    assert_eq!(ticks_in(runner.simulation().last_state()), 30);
    assert_eq!(runner.world().block(WorldPos::new(40, 0, 0)), ONE);
    assert_eq!(cube(&runner).0.x.to_bits(), 30.0_f32.to_bits());
    runner.step();
    assert_eq!(runner.fault(), None);
    assert_eq!(runner.tick(), Tick(42));
    assert_eq!(cube(&runner).0.x.to_bits(), 31.0_f32.to_bits());
}

#[test]
fn an_old_game_that_fails_to_save_is_paused_and_replaced_from_the_last_state() {
    let pairs = [("panic", "save"), ("at", "5")];
    let mut runner = start(&pairs);
    steps(&mut runner, 8);
    assert_eq!(runner.fault(), None);
    // Refused, so the fault of the old one shows.
    reload(&mut runner, &[("panic", "init")]).expect_err("refused");
    assert!(panic_of(runner.fault().expect("paused")).contains("in save"));

    assert_eq!(reload(&mut runner, &[]), Ok(()));
    assert_eq!(runner.fault(), None);
    assert_eq!(
        cube(&runner).0.x.to_bits(),
        0.0_f32.to_bits(),
        "the state taken as it started"
    );
}

#[test]
fn a_moved_slider_stays_and_an_untouched_default_gives_way() {
    let speed = ParamId::new(0);
    // Set by the player, then the new range and default, then what it is.
    for (set, declared, expected) in [
        (None, "0,4,2", 2.0),
        (Some(3.0), "0,4,2", 3.0),
        (Some(4.0), "0,2,1", 2.0),
    ] {
        let mut runner = start(&[]);
        if let Some(value) = set {
            runner.input_param(speed, value);
        }
        runner.step();
        assert_eq!(reload(&mut runner, &[("speed", declared)]), Ok(()));
        assert_eq!(runner.param_value(speed).to_bits(), f32::to_bits(expected));
        // The next tick carries it to the new game.
        runner.step();
        assert_eq!(cube(&runner).1.to_bits(), f32::to_bits(expected));
    }
}

#[test]
fn held_buttons_and_waiting_sounds_are_forgotten() {
    let mut runner = start(&[]);
    runner.input_button(Button::Space, true, false);
    steps(&mut runner, 6);
    assert_eq!(cube(&runner).0.y.to_bits(), 6.0_f32.to_bits(), "held");

    assert_eq!(reload(&mut runner, &[]), Ok(()));
    let mut sounds: Vec<SoundPlay> = Vec::new();
    runner.take_sounds(&mut sounds);
    assert_eq!(sounds, []);
    // The key repeats and no press comes: the new game does not see it.
    runner.input_button(Button::Space, true, true);
    steps(&mut runner, 2);
    assert_eq!(cube(&runner).0.y.to_bits(), 0.0_f32.to_bits());
    assert_eq!(runner.tick(), Tick(8));
}

/// Reloads `runner` with biomes and no more writes, then ticks and loads.
fn reload_biomes(runner: &mut Runner<ModuleGame>, extra: &[(&'static str, &'static str)]) {
    let mut pairs = vec![
        ("terrain", "fixture:stone"),
        ("land", "biomes"),
        ("calls", "0"),
    ];
    pairs.extend_from_slice(extra);
    assert_eq!(reload(runner, &pairs), Ok(()));
    runner.step();
    runner.finish_loading();
    assert_eq!(runner.fault(), None);
}

#[test]
fn a_reload_regenerates_only_for_biomes_that_changed() {
    const SAME: (&str, &str) = ("biomes", "fixture:low=-4,fixture:high=-4");
    let mut runner = start(&[("terrain", "fixture:stone"), ("land", "biomes"), SAME]);
    runner.step();
    runner.finish_loading();
    steps(&mut runner, 3);
    runner.finish_loading();
    assert_eq!(runner.fault(), None);
    // An edit above the ground, and the ground.
    let (written, ground) = (WorldPos::new(1, 0, 0), WorldPos::new(5, -10, 5));
    let both = |runner: &Runner<ModuleGame>| {
        let world = runner.world();
        (world.block(written), world.block(ground))
    };
    let red = |runner: &Runner<ModuleGame>| {
        let biomes = runner.world().biomes().expect("declared");
        biomes.colors[0].r.to_bits()
    };
    assert_eq!(both(&runner), (ONE, ONE));
    let before = chunks(&runner);
    let generated = runner.world().chunks_generated();

    reload_biomes(&mut runner, &[SAME]);
    assert_eq!(chunks(&runner), before);
    assert_eq!(runner.world().chunks_generated(), generated);
    assert_eq!(both(&runner), (ONE, ONE));
    assert_eq!(red(&runner), 1.0_f32.to_bits());

    reload_biomes(&mut runner, &[SAME, ("color", "0.5")]);
    assert_eq!(chunks(&runner), before);
    assert_eq!(runner.world().chunks_generated(), generated);
    assert_eq!(red(&runner), 0.5_f32.to_bits());

    // None declared: the request in force stays.
    reload_biomes(&mut runner, &[]);
    assert!(runner.world().biomes().is_none());
    assert_eq!(chunks(&runner), before);
    assert_eq!(both(&runner), (ONE, ONE));

    reload_biomes(
        &mut runner,
        &[("biomes", "fixture:low=-40,fixture:high=-40")],
    );
    assert!(runner.world().chunks_generated() > generated);
    assert_eq!(both(&runner), (BlockId::AIR, BlockId::AIR));

    reload_biomes(&mut runner, &[SAME]);
    assert_eq!(both(&runner), (ONE, ONE));
}

#[test]
fn a_reload_regenerates_only_for_trees_that_changed() {
    let with = |height: &'static str| {
        let mut pairs = FOREST.to_vec();
        for pair in &mut pairs {
            if pair.0 == "tree" {
                pair.1 = height;
            }
        }
        pairs
    };
    let mut runner = start(&with("4"));
    load(&mut runner);
    assert_eq!(runner.fault(), None);
    let grown = tree_blocks(&runner);
    let (at, _) = grown
        .iter()
        .find(|&&(_, block)| block == WOOD)
        .copied()
        .expect("a trunk");
    // Cut it, so that the terrain has an edit.
    let chop = format!("{}:{}:{}", at.x, at.y, at.z);
    let mut pairs = with("4");
    pairs.push(("chop", chop.as_str()));
    assert_eq!(reload(&mut runner, &pairs), Ok(()));
    load(&mut runner);
    assert_eq!(runner.world().block(at), BlockId::AIR);
    let edited = tree_blocks(&runner);
    let before = chunks(&runner);
    let generated = runner.world().chunks_generated();

    // Equal trees, without the cut: the chunks and the edit stay.
    assert_eq!(reload(&mut runner, &with("4")), Ok(()));
    load(&mut runner);
    assert_eq!(chunks(&runner), before);
    assert_eq!(runner.world().chunks_generated(), generated);
    assert_eq!(tree_blocks(&runner), edited);

    assert_eq!(reload(&mut runner, &with("9")), Ok(()));
    load(&mut runner);
    assert!(runner.world().chunks_generated() > generated);
    let taller = tree_blocks(&runner);
    assert_ne!(taller, grown);
    assert_ne!(taller, edited);

    assert_eq!(reload(&mut runner, &with("4")), Ok(()));
    load(&mut runner);
    assert_eq!(runner.fault(), None);
    assert_eq!(tree_blocks(&runner), edited);
}

#[test]
fn a_reload_keeps_the_settings_until_the_next_tick() {
    let pairs = [("echo", "1.5")];
    let mut runner = start(&pairs);
    runner.step();
    assert_eq!(echo(&runner), (1.5, 1.5));

    assert_eq!(reload(&mut runner, &pairs), Ok(()));
    assert_eq!(echo(&runner), (1.5, 1.5));
    // The new game, with the state of one tick run, asks for nothing now.
    runner.step();
    assert_eq!(echo(&runner), NO_ECHO_ASKED);
    assert_eq!(runner.fault(), None);
}
