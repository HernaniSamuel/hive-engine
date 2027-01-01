//! Tests of [`Runner::open`] and [`Runner::save`]: what a game keeps over a
//! restart.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use super::*;
use crate::{
    BlockDef, BlockId, CHUNK_SIZE, Game, Land, PresentInput, Setup, StreamArea, TerrainDef,
    TickInput, World, WorldGenDef, WorldPos,
};

/// What the test has the game do, and what the game was asked to restore.
#[derive(Default)]
struct Desk {
    /// Blocks to write by name, each in the first tick that can.
    puts: Vec<(WorldPos, &'static str)>,
    /// Blocks to copy, from and to: how a game writes one it did not declare.
    copies: Vec<(WorldPos, WorldPos)>,
    /// The seed of the terrain and the chunk, on x, at its centre; `None`
    /// does not stream.
    stream: Option<(u64, i64)>,
    /// The game's own state.
    state: Vec<u8>,
    refuse: bool,
    restored: Vec<Vec<u8>>,
    /// Each parameter change that reached a tick: its position and value.
    seen: Vec<(usize, f32)>,
}

/// A game of the blocks and parameters it is told to declare.
struct Keeper {
    blocks: &'static [&'static str],
    /// Name and largest value; each goes from 0 and starts at 1.
    params: &'static [(&'static str, f32)],
    ids: BTreeMap<&'static str, BlockId>,
    declared: Vec<ParamId>,
    desk: Rc<RefCell<Desk>>,
}

impl Game for Keeper {
    fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
        self.ids.insert("hive:air", BlockId::AIR);
        for &name in self.blocks {
            let id = setup.block(&BlockDef::new(name))?;
            self.ids.insert(name, id);
        }
        for &(name, max) in self.params {
            self.declared.push(setup.param(name, 0.0..=max, 1.0)?);
        }
        Ok(())
    }

    fn tick(&mut self, input: &TickInput, world: &mut World) {
        let mut desk = self.desk.borrow_mut();
        for (index, &id) in self.declared.iter().enumerate() {
            if let Some(value) = input.param(id) {
                desk.seen.push((index, value));
            }
        }
        if let Some((seed, x)) = desk.stream {
            let rock = self.ids["test:stone"];
            // Far above the chunks of these tests, so each is full of rock.
            let def = WorldGenDef {
                seed,
                land: Land::Hills(TerrainDef {
                    base_height: 1000.0,
                    amplitude: 0.0,
                    wavelength: 64.0,
                    octaves: 1,
                    roughness: 0.5,
                    soil_depth: 3,
                    surface: rock,
                    soil: rock,
                    rock,
                }),
                stages: Vec::new(),
            };
            let area = StreamArea {
                center: WorldPos::new(x * i64::from(CHUNK_SIZE), 0, 0),
                radius: 1,
            };
            world.stream(&def, &area).unwrap();
        }
        desk.puts
            .retain(|&(pos, name)| world.set_block(pos, self.ids[name]).is_err());
        desk.copies
            .retain(|&(from, to)| world.set_block(to, world.block(from)).is_err());
    }

    fn present(&self, _: &PresentInput, _: &mut Frame) {}

    fn save(&self, out: &mut Vec<u8>) {
        assert!(out.is_empty());
        out.extend_from_slice(&self.desk.borrow().state);
    }

    fn restore(&mut self, saved: &[u8]) -> Result<(), RestoreError> {
        let mut desk = self.desk.borrow_mut();
        // Before the first tick, so before anything changed a parameter.
        assert!(desk.seen.is_empty());
        desk.restored.push(saved.to_vec());
        if desk.refuse {
            return Err(RestoreError("not mine".to_owned()));
        }
        desk.state = saved.to_vec();
        Ok(())
    }
}

const BLOCKS: &[&str] = &["test:stone", "test:brick", "test:glass"];

/// The files of a save as storage holds them.
type Store = BTreeMap<String, Vec<u8>>;

fn files(store: &Store) -> Vec<(String, Vec<u8>)> {
    store.clone().into_iter().collect()
}

/// Saves into `store`, and says how many files came out.
fn save(runner: &mut Runner<Keeper>, store: &mut Store) -> usize {
    let changed = runner.save();
    let count = changed.len();
    for file in changed {
        store.insert(file.name, file.parts.concat());
    }
    count
}

fn keeper(
    blocks: &'static [&'static str],
    params: &'static [(&'static str, f32)],
    desk: &Rc<RefCell<Desk>>,
) -> Keeper {
    Keeper {
        blocks,
        params,
        ids: BTreeMap::new(),
        declared: Vec::new(),
        desk: Rc::clone(desk),
    }
}

/// A game of `blocks` over `store`, and its desk.
fn open(blocks: &'static [&'static str], store: &Store) -> (Runner<Keeper>, Rc<RefCell<Desk>>) {
    let desk = Rc::default();
    let game = keeper(blocks, &[], &desk);
    let runner = Runner::open(game, TickRate::DEFAULT, files(store)).unwrap();
    (runner, desk)
}

/// A tick that asks for the stream, its chunks, and a tick that writes.
fn settle(runner: &mut Runner<Keeper>) {
    runner.step();
    runner.finish_loading();
    runner.step();
}

fn name_at(runner: &Runner<Keeper>, pos: WorldPos) -> &str {
    let world = runner.world();
    let registry = world.inner().registry();
    let id = registry.id_at(world.block(pos).index()).unwrap();
    registry.name(id).unwrap()
}

fn at(x: i64, y: i64, z: i64) -> WorldPos {
    WorldPos::new(x, y, z)
}

#[test]
fn a_written_world_and_the_state_come_back_before_the_first_tick() {
    let mut store = Store::new();
    let (mut runner, desk) = open(BLOCKS, &store);
    assert!(desk.borrow().restored.is_empty(), "nothing to restore");
    desk.borrow_mut().puts = vec![
        (at(1, 2, 3), "test:brick"),
        (at(-40, 0, 7), "test:glass"),
        (at(100, 0, 0), "test:stone"),
    ];
    desk.borrow_mut().state = vec![7, 0, 9];
    runner.step();
    // A chunk dug back to air is an edit too.
    desk.borrow_mut().puts = vec![(at(100, 0, 0), "hive:air")];
    runner.step();
    assert!(save(&mut runner, &mut store) > 0);

    let (mut runner, desk) = open(BLOCKS, &store);
    assert_eq!(desk.borrow().restored, [vec![7, 0, 9]]);
    assert_eq!(name_at(&runner, at(1, 2, 3)), "test:brick");
    assert_eq!(name_at(&runner, at(-40, 0, 7)), "test:glass");
    assert_eq!(name_at(&runner, at(100, 0, 0)), "hive:air");
    assert_eq!(save(&mut runner, &mut store), 0, "opening changes nothing");
    runner.step();
    assert_eq!(save(&mut runner, &mut store), 0);
    assert_eq!(desk.borrow().restored.len(), 1);
}

/// A first save can be interrupted after its regions and before `world.hive`,
/// which is written last (ADR 0032).
#[test]
fn a_save_without_world_hive_opens_and_restores_nothing() {
    let mut store = Store::new();
    let (mut runner, desk) = open(BLOCKS, &store);
    desk.borrow_mut().puts = vec![(at(1, 2, 3), "test:brick")];
    desk.borrow_mut().state = vec![7];
    runner.step();
    save(&mut runner, &mut store);
    assert!(store.remove(WORLD_FILE).is_some());
    assert!(!store.is_empty(), "a region is left");

    let (mut runner, desk) = open(BLOCKS, &store);
    assert!(desk.borrow().restored.is_empty());
    assert_eq!(name_at(&runner, at(1, 2, 3)), "test:brick");
    // The next save writes the state it lacks, and nothing else.
    assert_eq!(save(&mut runner, &mut store), 1);
    assert!(store.contains_key(WORLD_FILE));
}

#[test]
fn a_second_save_with_nothing_changed_gives_no_file() {
    let mut store = Store::new();
    let (mut runner, desk) = open(BLOCKS, &store);
    // A game with nothing of its own still gets its `world.hive`.
    assert_eq!(save(&mut runner, &mut store), 1);
    assert_eq!(save(&mut runner, &mut store), 0);
    desk.borrow_mut().puts = vec![(at(0, 0, 0), "test:brick")];
    runner.step();
    assert_eq!(save(&mut runner, &mut store), 1);
    assert_eq!(save(&mut runner, &mut store), 0);
    desk.borrow_mut().state = vec![1];
    assert_eq!(save(&mut runner, &mut store), 1);
    assert!(store.contains_key(WORLD_FILE));
}

#[test]
fn a_streamed_world_comes_back_each_terrain_with_its_edits() {
    let mut store = Store::new();
    let (mut runner, desk) = open(BLOCKS, &store);
    // One edit in a chunk that leaves before the save, one in a chunk still
    // loaded and already stale when the save happens.
    let (left, stayed) = (at(1, 1, 1), at(20 * 32 + 1, 1, 1));
    desk.borrow_mut().stream = Some((1, 0));
    desk.borrow_mut().puts = vec![(left, "test:brick")];
    settle(&mut runner);
    desk.borrow_mut().stream = Some((1, 20));
    desk.borrow_mut().puts = vec![(stayed, "test:glass")];
    settle(&mut runner);
    assert!(!runner.world().is_loaded(left));
    desk.borrow_mut().stream = Some((2, 20));
    runner.step();
    assert!(save(&mut runner, &mut store) > 0);

    let (mut runner, desk) = open(BLOCKS, &store);
    desk.borrow_mut().stream = Some((1, 20));
    settle(&mut runner);
    assert_eq!(name_at(&runner, stayed), "test:glass");
    desk.borrow_mut().stream = Some((1, 0));
    settle(&mut runner);
    assert_eq!(name_at(&runner, left), "test:brick");
    assert_eq!(save(&mut runner, &mut store), 0, "nothing was written");
    desk.borrow_mut().stream = Some((2, 0));
    settle(&mut runner);
    assert_eq!(name_at(&runner, left), "test:stone", "the other has none");
}

#[test]
fn blocks_declared_in_another_order_keep_their_names() {
    let mut store = Store::new();
    let (mut runner, desk) = open(BLOCKS, &store);
    desk.borrow_mut().puts = vec![(at(0, 0, 0), "test:brick"), (at(1, 0, 0), "test:glass")];
    runner.step();
    save(&mut runner, &mut store);

    let (runner, _) = open(&["test:new", "test:glass", "test:brick"], &store);
    assert_eq!(name_at(&runner, at(0, 0, 0)), "test:brick");
    assert_eq!(name_at(&runner, at(1, 0, 0)), "test:glass");
}

#[test]
fn a_block_no_longer_declared_is_magenta_and_keeps_its_name() {
    let mut store = Store::new();
    let (mut runner, desk) = open(BLOCKS, &store);
    desk.borrow_mut().puts = vec![(at(0, 0, 0), "test:glass")];
    runner.step();
    save(&mut runner, &mut store);

    let (mut runner, desk) = open(&["test:stone"], &store);
    assert_eq!(name_at(&runner, at(0, 0, 0)), "test:glass");
    let world = runner.world();
    let glass = world.block(at(0, 0, 0));
    assert_eq!(glass.index(), 2, "after the game's own blocks");
    let registry = world.inner().registry();
    let properties = registry
        .properties(registry.id_at(glass.index()).unwrap())
        .unwrap();
    assert_eq!(
        properties.color.map(f32::to_bits),
        [1.0_f32, 0.0, 1.0].map(f32::to_bits)
    );
    assert!(properties.opaque && properties.textures.is_none());
    // The game may write it, and it is saved under its name: here into
    // another region, which gets a file of its own.
    desk.borrow_mut().copies = vec![(at(0, 0, 0), at(1000, 0, 0))];
    runner.step();
    assert!(desk.borrow().copies.is_empty());
    save(&mut runner, &mut store);

    let (runner, _) = open(BLOCKS, &store);
    for pos in [at(0, 0, 0), at(1000, 0, 0)] {
        assert_eq!(name_at(&runner, pos), "test:glass");
        assert_eq!(runner.world().block(pos).index(), 3, "as declared");
    }
}

#[test]
fn parameters_come_back_clamped_and_those_no_longer_declared_are_forgotten() {
    const BEFORE: &[(&str, f32)] = &[("test:speed", 10.0), ("test:gone", 10.0)];
    const AFTER: &[(&str, f32)] = &[("test:new", 10.0), ("test:speed", 5.0)];
    let mut store = Store::new();
    let desk = Rc::default();
    let game = keeper(BLOCKS, BEFORE, &desk);
    let mut runner = Runner::open(game, TickRate::DEFAULT, Vec::new()).unwrap();
    let [speed, gone] = [0, 1].map(|i| runner.simulation().game().declared[i]);
    runner.input_param(speed, 8.0);
    runner.input_param(gone, 3.0);
    // Saved though no tick has seen them yet.
    save(&mut runner, &mut store);

    let desk: Rc<RefCell<Desk>> = Rc::default();
    let game = keeper(BLOCKS, AFTER, &desk);
    let mut runner = Runner::open(game, TickRate::DEFAULT, files(&store)).unwrap();
    let [new, speed] = [0, 1].map(|i| runner.simulation().game().declared[i]);
    assert_eq!(runner.param_value(speed).to_bits(), 5.0_f32.to_bits());
    assert_eq!(runner.param_value(new).to_bits(), 1.0_f32.to_bits());
    runner.step();
    assert_eq!(desk.borrow().seen, [(0, 1.0), (1, 5.0)]);
    assert_eq!(save(&mut runner, &mut store), 1);
    let saved = Save::open(files(&store)).unwrap();
    let named = [("test:new".to_owned(), 1.0), ("test:speed".to_owned(), 5.0)];
    assert_eq!(saved.state().1, named);
}

#[test]
fn a_refused_restore_and_a_damaged_file_are_errors() {
    let mut store = Store::new();
    let (mut runner, _) = open(BLOCKS, &store);
    save(&mut runner, &mut store);

    let desk: Rc<RefCell<Desk>> = Rc::default();
    desk.borrow_mut().refuse = true;
    let game = keeper(BLOCKS, &[], &desk);
    let error = Runner::open(game, TickRate::DEFAULT, files(&store))
        .err()
        .expect("refused");
    assert_eq!(error, OpenError::Game(RestoreError("not mine".to_owned())));
    assert_eq!(
        error.to_string(),
        "the game could not restore its state: not mine"
    );

    // Without `world.hive` there is nothing to refuse.
    let game = keeper(BLOCKS, &[], &desk);
    assert!(Runner::open(game, TickRate::DEFAULT, Vec::new()).is_ok());
    assert_eq!(desk.borrow().restored.len(), 1);

    let damaged = vec![(WORLD_FILE.to_owned(), b"HIVE".to_vec())];
    let game = keeper(BLOCKS, &[], &desk);
    let error = Runner::open(game, TickRate::DEFAULT, damaged).err();
    assert!(matches!(
        error,
        Some(OpenError::Save(SaveError::Damaged { .. }))
    ));

    // The game's own declarations still fail as they do without a save.
    let game = keeper(&["test:stone", "test:stone"], &[], &desk);
    let error = Runner::open(game, TickRate::DEFAULT, files(&store)).err();
    assert!(matches!(
        error,
        Some(OpenError::Setup(SetupError::DuplicateName(_)))
    ));
}
