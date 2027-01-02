//! Tests of the stages a linked game writes: what its code sees and writes, on
//! which thread, and what a world does with it. What a save calls them is
//! tested in `streaming`.

mod maps;
mod reload;

use std::collections::BTreeSet;
use std::time::Duration;

use hive_api::KnownNames;
use hive_persistence::Save;
use hive_world::{BlockProperties, BlockRegistry, ChunkPos, LocalPos, RegistryBuilder};

use super::*;
use crate::module_game::tests::game;
use crate::program::Run;
use crate::streaming::decoded_generator;
use crate::{
    BiomeDef, BiomeLayout, Climate, Color, Fill, Frame, Game, GameFault, Growth, OpenError,
    PresentInput, Runner, SaveFile, Setup, SetupError, StreamArea, TerrainDef, TickInput, TickRate,
    TreeDef, World, WorldPos, WorldState,
};

const AIR: hive_api::BlockId = hive_api::BlockId::AIR;
/// The blocks of [`registry`], in its order.
const GRASS: hive_api::BlockId = hive_api::BlockId::new(1);
const STONE: hive_api::BlockId = hive_api::BlockId::new(2);
const WOOD: hive_api::BlockId = hive_api::BlockId::new(3);
const BRICK: hive_api::BlockId = hive_api::BlockId::new(4);
/// One that the game did not declare.
const UNKNOWN: hive_api::BlockId = hive_api::BlockId::new(5);

const NAMES: [&str; 4] = ["test:grass", "test:stone", "test:wood", "test:brick"];

fn registry() -> BlockRegistry {
    let mut builder = RegistryBuilder::new();
    for name in NAMES {
        let properties = BlockProperties {
            color: [0.5; 3],
            opaque: true,
            textures: None,
        };
        builder.register(name, properties).expect("a new name");
    }
    builder.build()
}

type Write = dyn Fn(&StageWorld, StageId, &mut StageChunk<'_>) + Send + Sync;
type Plan = dyn Fn(&StageWorld, StageId, &MapRegion<'_>) -> Vec<u8> + Send + Sync;
type Form = dyn Fn(&StageWorld, StageId, &mut ShapeColumn<'_>) + Send + Sync;

/// Stages that run closures, which are told the world their copy was started
/// for.
struct Code {
    write: Arc<Write>,
    plan: Arc<Plan>,
    form: Arc<Form>,
    world: Option<StageWorld>,
    /// The worlds any copy was started for.
    starts: Arc<Mutex<Vec<StageWorld>>>,
}

impl Code {
    fn new(
        write: impl Fn(&StageWorld, StageId, &mut StageChunk<'_>) + Send + Sync + 'static,
    ) -> Self {
        Self {
            write: Arc::new(write),
            plan: Arc::new(|_, _, _| panic!("no stage has a map")),
            form: Arc::new(|_, _, _| panic!("no stage shapes the ground")),
            world: None,
            starts: Arc::default(),
        }
    }

    /// The same with `plan` for the maps.
    fn planning(
        self,
        plan: impl Fn(&StageWorld, StageId, &MapRegion<'_>) -> Vec<u8> + Send + Sync + 'static,
    ) -> Self {
        Self {
            plan: Arc::new(plan),
            ..self
        }
    }

    /// The same with `form` for the ground.
    fn forming(
        self,
        form: impl Fn(&StageWorld, StageId, &mut ShapeColumn<'_>) + Send + Sync + 'static,
    ) -> Self {
        Self {
            form: Arc::new(form),
            ..self
        }
    }

    fn started(&self) -> &StageWorld {
        self.world.as_ref().expect("started before it is asked")
    }
}

impl From<Code> for StageCode {
    fn from(code: Code) -> Self {
        (Box::new(code) as Box<dyn Stages>).into()
    }
}

impl Stages for Code {
    fn copy(&self) -> Box<dyn Stages> {
        Box::new(Self {
            write: Arc::clone(&self.write),
            plan: Arc::clone(&self.plan),
            form: Arc::clone(&self.form),
            world: None,
            starts: Arc::clone(&self.starts),
        })
    }

    fn start(&mut self, world: &StageWorld) {
        self.starts.lock().unwrap().push(world.clone());
        self.world = Some(world.clone());
    }

    fn run(&mut self, stage: StageId, chunk: &mut StageChunk<'_>) {
        (self.write)(self.started(), stage, chunk);
    }

    fn map(&mut self, stage: StageId, region: &MapRegion<'_>) -> Vec<u8> {
        (self.plan)(self.started(), stage, region)
    }

    fn shape(&mut self, stage: StageId, column: &mut ShapeColumn<'_>) {
        (self.form)(self.started(), stage, column);
    }
}

/// A stage called `name`, with the one value `size`.
fn declared(name: &str) -> StageDef {
    StageDef {
        name: name.to_owned(),
        version: 1,
        values: vec!["size".to_owned()],
        ..StageDef::default()
    }
}

fn used(stage: u8, place: Place, value: f32) -> StageUse {
    StageUse {
        stage: StageId::new(stage),
        place,
        values: vec![value],
    }
}

/// Flat ground at y 10, of grass over stone.
fn flat() -> TerrainDef {
    TerrainDef {
        base_height: 10.0,
        amplitude: 0.0,
        wavelength: 64.0,
        octaves: 1,
        roughness: 0.5,
        soil_depth: 1,
        surface: GRASS,
        soil: GRASS,
        rock: STONE,
    }
}

/// Two biomes, one of grass and one of stone, with trees of wood on both.
fn biomes() -> ([BiomeDef; 2], [TreeDef; 1]) {
    let biome = |name: &str, temperature, surface| BiomeDef {
        name: name.to_owned(),
        color: Color::default(),
        climate: Climate {
            temperature,
            humidity: 0.5,
        },
        land: TerrainDef { surface, ..flat() },
        high: None,
    };
    let names = ["test:rocks", "test:plains"];
    let tree = TreeDef {
        name: "test:trunk".to_owned(),
        trunk: WOOD,
        height: [3, 5],
        crown: None,
        spacing: 4,
        on: vec![GRASS, STONE],
        grows: names
            .iter()
            .map(|name| Growth {
                biome: (*name).to_owned(),
                density: 1.0,
            })
            .collect(),
    };
    let [rocks, plains] = names;
    (
        [biome(rocks, 0.2, STONE), biome(plains, 0.8, GRASS)],
        [tree],
    )
}

fn empty(stages: Vec<StageUse>) -> crate::WorldGenDef {
    crate::WorldGenDef {
        seed: 7,
        land: crate::Land::Empty,
        stages,
    }
}

fn woods(stages: Vec<StageUse>) -> crate::WorldGenDef {
    crate::WorldGenDef {
        land: crate::Land::Biomes(BiomeLayout {
            size: 64.0,
            blend: 0.1,
            trees: 1.0,
            sea: None,
        }),
        ..empty(stages)
    }
}

/// The terrain of `def` in the world of [`biomes`], for a game that declared
/// `stages`.
fn terrain(stages: &WorldStages, def: &crate::WorldGenDef) -> Terrain {
    let (biomes, trees) = biomes();
    let registry = registry();
    let biomes = convert::engine_biomes(&registry, &biomes, &trees);
    convert::engine_world_gen(&registry, biomes.as_ref(), Some(stages), def)
        .expect("declared")
        .clamped()
}

fn chunk(x: i64, y: i64, z: i64) -> ChunkPos {
    ChunkPos::new(x, y, z).expect("in range")
}

fn made(generator: &Generator, pos: ChunkPos) -> Result<ChunkBlocks, StageError> {
    let mut blocks = ChunkBlocks::new();
    generator.generate(pos, &mut blocks)?;
    Ok(blocks)
}

fn local(x: u8, y: u8, z: u8) -> hive_api::LocalPos {
    hive_api::LocalPos::new(x, y, z).expect("in a chunk")
}

/// A world of [`registry`] and [`biomes`] whose game declared `stages`.
fn world(jobs: &Jobs, stages: Vec<StageDef>, code: impl Into<StageCode>) -> WorldState {
    let (biomes, trees) = biomes();
    WorldState::new(registry(), jobs)
        .with_biomes(&biomes, &trees)
        .with_stages(stages, code.into(), jobs)
}

/// Around the origin.
const AREA: StreamArea = StreamArea {
    center: WorldPos::new(0, 0, 0),
    radius: 1,
};

/// Streams `def` over [`AREA`] and loads it all.
fn load(world: &mut WorldState, def: &crate::WorldGenDef) {
    world.stream(def, &AREA).expect("valid");
    world.finish_loading();
}

#[test]
fn a_stage_alone_makes_a_world_over_an_empty_land() {
    let code = Code::new(|world, _, chunk| {
        assert_eq!(world.biomes, [""; 0]);
        assert_eq!((chunk.ground(3, 4), chunk.chunk_ground(0, 0)), (None, None));
        assert_eq!(chunk.uniform(), Some(AIR));
        // A floor of stone with a brick on it.
        if chunk.position().y() < 0 {
            chunk.fill(STONE);
        } else if chunk.position() == hive_api::ChunkPos::new(0, 0, 0).expect("in range") {
            chunk.set(local(1, 0, 2), BRICK);
        }
    });
    let mut world = world(&Jobs::inline(), vec![declared("test:floor")], code);
    load(&mut world, &empty(vec![used(0, Place::BeforeTrees, 0.0)]));
    let block = |x, y, z| world.block(WorldPos::new(x, y, z));
    assert_eq!([block(1, -1, 2), block(-9, -32, 30)], [STONE; 2]);
    assert_eq!(block(1, 0, 2), BRICK);
    assert_eq!([block(2, 0, 2), block(1, 1, 2), block(33, 0, 2)], [AIR; 3]);
    // One fill is stored as one block, and a chunk left alone as air.
    let chunks = || world.inner().chunks();
    assert!(chunks().all(|(pos, c)| (pos.y() < 0) == c.uniform().is_some()));
    assert_eq!(chunks().filter(|(pos, _)| pos.y() >= 0).count(), 1);
}

#[test]
fn stages_run_in_their_place_and_see_what_those_before_them_wrote() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&log);
    let code = Code::new(move |_, stage, chunk| {
        let mut count = |block| {
            let mut count = 0;
            for index in 0..32 * 32 * 32_u32 {
                let [x, z, y] = [index % 32, index / 32 % 32, index / 1024].map(|v| v as u8);
                count += u32::from(chunk.get(local(x, y, z)) == block);
            }
            count
        };
        let found = (stage.index(), count(WOOD) > 0, count(BRICK));
        seen.lock().unwrap().push(found);
        // Each leaves a brick of its own, far above the trees.
        chunk.set(local(stage.index() as u8, 31, 0), BRICK);
    });
    let stages = ["test:a", "test:b", "test:c", "test:d"].map(declared);
    let stages = WorldStages::new(stages.to_vec(), code.into(), 5, &Jobs::inline());
    // Listed out of place: the order within a place is that of the list.
    let def = woods(vec![
        used(2, Place::AfterTrees, 0.0),
        used(1, Place::BeforeTrees, 0.0),
        used(0, Place::AfterTrees, 0.0),
        used(3, Place::BeforeTrees, 0.0),
    ]);
    let with = made(&terrain(&stages, &def).generator(), chunk(0, 0, 0)).expect("declared blocks");
    assert_eq!(
        *log.lock().unwrap(),
        [(1, false, 0), (3, false, 1), (2, true, 2), (0, true, 3)]
    );
    // Nothing else of the chunk changed.
    let without = made(
        &terrain(&stages, &woods(Vec::new())).generator(),
        chunk(0, 0, 0),
    )
    .expect("no stage");
    let differing = with.blocks().zip(without.blocks()).filter(|(a, b)| a != b);
    assert_eq!(differing.count(), 4);
}

#[test]
fn what_a_stage_wrote_before_the_trees_is_not_grown_over() {
    // A roof right over the ground: no trunk finds air there.
    let code = Code::new(|_, _, chunk| {
        for (x, z) in (0..32).flat_map(|x| (0..32).map(move |z| (x, z))) {
            chunk.set(local(x, 11, z), BRICK);
        }
    });
    let stages = WorldStages::new(vec![declared("test:roof")], code.into(), 5, &Jobs::inline());
    let row = |place| {
        let def = woods(vec![used(0, place, 0.0)]);
        let blocks = made(&terrain(&stages, &def).generator(), chunk(0, 0, 0)).expect("declared");
        let wood = blocks.blocks().filter(|(_, id)| id.index() == WOOD.index());
        let roof = (0..32).flat_map(|x| (0..32).map(move |z| (x, z)));
        let roof = roof.filter(|&(x, z)| {
            let at = LocalPos::new(x, 11, z).expect("in a chunk");
            blocks.get(at).index() == BRICK.index()
        });
        (wood.count(), roof.count())
    };
    let (under_trees, whole) = row(Place::BeforeTrees);
    let (cut, over) = row(Place::AfterTrees);
    assert_eq!((whole, over), (1024, 1024));
    assert!(under_trees > 0 && cut > 0, "the trees go on above the roof");
}

#[test]
fn a_stage_that_touches_nothing_leaves_the_land_as_it_was() {
    let code = Code::new(|_, _, chunk| {
        // Reading, and writing what is there, change nothing.
        let at = local(5, 10, 5);
        let found = chunk.get(at);
        chunk.set(at, found);
    });
    let stages = WorldStages::new(vec![declared("test:idle")], code.into(), 5, &Jobs::inline());
    let with = terrain(&stages, &woods(vec![used(0, Place::AfterTrees, 0.0)]));
    let without = terrain(&stages, &woods(Vec::new()));
    assert_ne!(with, without);
    let [with, without] = [with, without].map(|terrain| terrain.generator());
    for pos in [
        chunk(0, 0, 0),
        chunk(-3, 0, 2),
        chunk(0, -1, 0),
        chunk(0, 1, 0),
    ] {
        // Also how the chunk is stored, which `Debug` shows.
        let [a, b] = [&with, &without].map(|generator| made(generator, pos).expect("made"));
        assert!(a == b, "{pos:?}");
        assert_eq!(format!("{a:?}"), format!("{b:?}"), "{pos:?}");
    }
}

/// The ball of `hive-api`'s fixture, hosted, for jobs of `jobs`.
fn hosted_stages(jobs: &Jobs) -> WorldStages {
    let options = [
        ("blocks", "fixture:stone,fixture:glass"),
        ("ball", "1"),
        ("ball_block", "fixture:glass"),
    ];
    hosted_with(&options, jobs)
}

/// The stages of `hive-api`'s fixture with these options, hosted, for jobs of
/// `jobs`.
fn hosted_with(options: &[(&str, &str)], jobs: &Jobs) -> WorldStages {
    let mut game = game(options);
    let declared = game
        .start(TickRate::DEFAULT, &KnownNames::default())
        .expect("the fixture starts");
    let code = game.stage_code(&declared).expect("it has stages");
    // `hive:air` is not declared.
    let blocks = declared.blocks.len() + 1;
    let code = code.expect("it declared one");
    WorldStages::new(declared.stages, code, blocks, jobs)
}

/// `terrain` as a job sent to another copy of the program has it.
fn sent(terrain: &Terrain) -> Terrain {
    let mut bytes = Vec::new();
    terrain.encode(&mut bytes);
    bytes.push(7);
    let mut rest = &bytes[..];
    let sent = Terrain::decode(&mut rest);
    assert_eq!(rest, [7], "what follows is left");
    sent
}

#[test]
fn a_terrain_of_a_hosted_game_sent_to_a_worker_makes_the_same_chunks() {
    let jobs = Jobs::inline();
    let stages = hosted_stages(&jobs);
    // The ball is in the cell at the origin, of 8 by 8 chunk columns, its middle
    // at height 232.
    let [whole, small] = [40.0, 3.0]
        .map(|radius| terrain(&stages, &empty(vec![used(0, Place::AfterTrees, radius)])));
    assert!(whole.travels());
    let [there, there_small] = [&whole, &small].map(sent);
    assert_eq!([&there, &there_small], [&whole, &small]);
    // One source for both, and so one instance for each thread, apart from the
    // sender's.
    let source = |terrain: &Terrain| Arc::as_ptr(terrain.source.as_ref().expect("stages"));
    assert_eq!(source(&there), source(&there_small));
    assert_ne!(source(&there), source(&whole));

    let mut glass = 0;
    let [here, there] = [&whole, &there].map(Terrain::generator);
    for (x, z) in (0..8).flat_map(|x| (0..8).map(move |z| (x, z))) {
        let pos = chunk(x, 7, z);
        let [here, there] = [&here, &there].map(|generator| made(generator, pos).expect("made"));
        assert!(here == there, "{pos:?}");
        glass += here.blocks().filter(|(_, id)| id.index() == 2).count();
    }
    assert!(glass > 10_000, "{glass}");
}

#[test]
fn the_side_of_a_map_and_the_limit_of_the_ground_are_sent_too() {
    let jobs = Jobs::inline();
    let limits = |terrain: &Terrain| {
        let [stage] = terrain.stages() else {
            panic!("one stage: {terrain:?}");
        };
        (stage.map, stage.ground)
    };
    let options = [
        // As many as the blocks of `registry`, which the land is of.
        ("blocks", "fixture:a,fixture:b,fixture:c,fixture:brick"),
        ("trench", "1"),
        ("trench_row", "1"),
        ("trench_block", "fixture:brick"),
    ];
    let listed = terrain(
        &hosted_with(&options, &jobs),
        &woods(vec![used(0, Place::BeforeTrees, 6.0)]),
    );
    let there = sent(&listed);
    assert_eq!(there, listed);
    assert_eq!(limits(&there), (Some(16), Some(6)));
    // What a worker needs them for: its chunks are those of the page.
    let chunks = [chunk(0, 0, 0), chunk(0, 0, 1), chunk(-3, 0, 16)];
    let trench = |terrain: &Terrain| {
        let generator = terrain.generator();
        let blocks = chunks.map(|pos| made(&generator, pos).expect("made"));
        let has_brick = |blocks: &ChunkBlocks| {
            let mut blocks = blocks.blocks();
            blocks.any(|(_, id)| id.index() == BRICK.index())
        };
        (blocks.each_ref().map(has_brick), blocks)
    };
    let page = trench(&listed);
    assert_eq!(page.0, [true, false, true]);
    assert!(page == trench(&there));

    // A reload's module may declare others under the same version: the terrain
    // that goes over to it takes them, and a worker too.
    let mut new = hosted_with(&options, &jobs);
    new.declared[0].map = Some(32);
    new.declared[0].ground = Some(9);
    let moved = listed.moved_to(&new).expect("the same stage");
    assert_eq!(limits(&moved), (Some(32), Some(9)));
    let there = sent(&moved);
    assert_eq!(there, moved);
    assert_eq!(limits(&there), (Some(32), Some(9)));
}

#[test]
fn two_terrains_that_alternate_in_a_worker_keep_their_regions() {
    let jobs = Jobs::inline();
    let options = [
        ("blocks", "fixture:stone,fixture:glass"),
        ("trench", "1"),
        ("trench_block", "fixture:glass"),
    ];
    let stages = hosted_with(&options, &jobs);
    // Terrains that differ in the depth of the trench, which the map has. Each
    // job brings its own copy of one.
    let [a, b, c] = [6.0, 5.0, 4.0]
        .map(|depth| terrain(&stages, &woods(vec![used(0, Place::BeforeTrees, depth)])));
    let job = |terrain: &Terrain| {
        let generator = decoded_generator(&sent(terrain));
        made(&generator, chunk(0, 0, 0)).expect("made");
        generator
    };
    let [first, second] = [&a, &b].map(job);
    // A generator holds its regions, so the same one makes none again.
    for _ in 0..3 {
        assert!(Arc::ptr_eq(&job(&a), &first));
        assert!(Arc::ptr_eq(&job(&b), &second));
    }
    // A third takes the place of the one used longest ago, which is not the one
    // made first.
    job(&a);
    job(&c);
    assert!(Arc::ptr_eq(&job(&a), &first));
    assert!(!Arc::ptr_eq(&job(&b), &second));
}

#[test]
fn what_a_hosted_game_shares_is_forgotten_with_its_last_terrain() {
    let jobs = Jobs::inline();
    let stages = hosted_stages(&jobs);
    let numbers = {
        let shared = stages.source.shared.as_ref().expect("a module");
        [shared.wasm.number(), shared.init.number()]
    };
    let listed = terrain(&stages, &empty(vec![used(0, Place::AfterTrees, 40.0)]));
    drop(stages);
    assert!(numbers.iter().all(|&number| shared(number).is_some()));
    // What a job made of them stays whole.
    let there = sent(&listed);
    drop(listed);
    assert!(numbers.iter().all(|&number| shared(number).is_none()));
    assert!(made(&there.generator(), chunk(0, 0, 0)).is_ok());
}

#[test]
fn a_terrain_of_a_linked_game_is_sent_without_its_stages() {
    let code = Code::new(|_, _, chunk| chunk.fill(BRICK));
    let stages = WorldStages::new(vec![declared("test:fill")], code.into(), 5, &Jobs::inline());
    let listed = terrain(&stages, &woods(vec![used(0, Place::AfterTrees, 1.0)]));
    assert!(!listed.travels());
    // As the map of the biomes takes it, which asks for the ground.
    let there = sent(&listed);
    assert_eq!(there, Terrain::from(listed.world.clone()));
    assert!(there.travels());
    assert_eq!(
        there.generator().ground(5, 5),
        listed.generator().ground(5, 5)
    );
}

#[test]
fn the_map_and_the_chunks_sent_to_a_worker_share_a_generator() {
    let jobs = Jobs::inline();
    let stages = hosted_stages(&jobs);
    let listed = terrain(&stages, &empty(vec![used(0, Place::AfterTrees, 40.0)]));
    // Each job brings its own copy of the terrain.
    let first = decoded_generator(&sent(&listed));
    let second = decoded_generator(&sent(&listed));
    assert!(Arc::ptr_eq(&first, &second));
}

/// The seed of a chunk, as a stage of the engine's called `test:asks` gets it.
fn chunk_seed(seed: u64, pos: ChunkPos) -> u64 {
    struct Seed(Arc<Mutex<u64>>);

    impl Stage for Seed {
        fn name(&self) -> &'static str {
            "test:asks"
        }

        fn run(&self, context: &StageContext<'_>, _: &mut ChunkBlocks) -> Result<(), StageError> {
            *self.0.lock().unwrap() = context.chunk_seed();
            Ok(())
        }
    }

    let found = Arc::default();
    let stage = Box::new(Seed(Arc::clone(&found)));
    made(&Generator::with_stages(seed, vec![stage]), pos).expect("made");
    *found.lock().unwrap()
}

#[test]
fn a_stage_is_told_the_land_the_seeds_and_its_values() {
    type Column = (i64, i64, Option<Ground>);
    let log = Arc::new(Mutex::new((None, Vec::<Column>::new())));
    let seen = Arc::clone(&log);
    let code = Code::new(move |_, _, chunk| {
        let mut seen = seen.lock().unwrap();
        seen.0 = Some((chunk.position(), chunk.seed()));
        // Its own column and far ones.
        for (cx, cz) in [(-2, 3), (40, -7)] {
            let ground = chunk.chunk_ground(cx, cz).expect("in the world");
            for (x, z) in [(0_u8, 0_u8), (31, 5)] {
                let (bx, bz) = (cx * 32 + i64::from(x), cz * 32 + i64::from(z));
                assert_eq!(chunk.ground(bx, bz), Some(ground.at(x, z)));
                seen.1.push((bx, bz, Some(ground.at(x, z))));
            }
        }
        for x in [-900, 0, 77, 500] {
            seen.1.push((x, 11, chunk.ground(x, 11)));
        }
        assert_eq!(chunk.chunk_ground(i64::MAX, 0), None);
        assert_eq!(chunk.map(0, 0), None, "it declared no map");
    });
    let starts = Arc::clone(&code.starts);
    let stages = WorldStages::new(vec![declared("test:asks")], code.into(), 5, &Jobs::inline());
    let terrain = terrain(&stages, &woods(vec![used(0, Place::AfterTrees, 2.5)]));
    let generator = terrain.generator();
    let pos = chunk(-2, 0, 3);
    made(&generator, pos).expect("made");

    let (place, columns) = &*log.lock().unwrap();
    let position = hive_api::ChunkPos::new(-2, 0, 3).expect("in range");
    assert_eq!(*place, Some((position, chunk_seed(7, pos))));
    let starts = starts.lock().unwrap();
    let [world] = &starts[..] else {
        panic!("one copy, started once: {starts:?}");
    };
    assert_eq!(
        *world,
        StageWorld {
            seed: 7,
            biomes: vec!["test:plains".to_owned(), "test:rocks".to_owned()],
            stages: vec![StageStart {
                stage: StageId::new(0),
                seed: terrain.world.stage_seed("test:asks"),
                values: vec![2.5],
            }],
        }
    );
    let mut names = BTreeSet::new();
    for &(x, z, ground) in columns {
        let ground = ground.expect("every column of the world has ground");
        let engine = generator.ground(x, z).expect("ground");
        assert_eq!((ground.height, ground.water), (10, None));
        assert_eq!(ground.height, engine.height);
        assert_eq!(ground.surface.index(), engine.surface.index());
        let name = &world.biomes[ground.biome.expect("a land of biomes").index()];
        let surface = if name == "test:plains" { GRASS } else { STONE };
        assert_eq!(ground.surface, surface, "{name} at {x}, {z}");
        names.insert(name);
    }
    assert_eq!(names.len(), 2, "the columns are of both biomes");
}

/// Writes by the seed of the chunk, the land and a value, and keeps the ground
/// of the last chunk column, as a game's stage would.
fn scattered() -> Code {
    Code::new(|world, _, chunk| {
        let position = chunk.position();
        let ground = chunk
            .chunk_ground(position.x(), position.z())
            .expect("in the world");
        let size = world.stages[0].values[0];
        let mut state = chunk.seed() ^ world.stages[0].seed;
        for _ in 0..200 {
            state = state.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(1);
            let [x, y, z] = [58, 52, 46].map(|shift| (state >> shift) as u8 % 32);
            if f32::from(y) < size && chunk.get(local(x, y, z)) == AIR {
                chunk.set(local(x, y, z), ground.at(x, z).surface);
            }
        }
    })
}

/// The `chunks` of `terrain`, each after its index, made by `threads` threads
/// that take turns in the order of the indices `order`.
fn made_by(
    threads: usize,
    terrain: &Terrain,
    chunks: &[ChunkPos],
    order: &[usize],
) -> Vec<(usize, ChunkBlocks)> {
    let generator = terrain.generator();
    let mut all: Vec<(usize, ChunkBlocks)> = std::thread::scope(|scope| {
        let generator = &generator;
        let workers: Vec<_> = (0..threads)
            .map(|first| {
                let turns = order.iter().copied().skip(first).step_by(threads);
                scope.spawn(move || {
                    turns
                        .map(|i| (i, made(generator, chunks[i]).expect("made")))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| worker.join().expect("no panic"))
            .collect()
    });
    all.sort_by_key(|&(i, _)| i);
    all
}

#[test]
fn threads_and_the_order_of_the_chunks_do_not_change_them() {
    let code = scattered();
    let starts = Arc::clone(&code.starts);
    let stages = WorldStages::new(
        vec![declared("test:scattered")],
        code.into(),
        5,
        &Jobs::inline(),
    );
    let terrain = terrain(&stages, &woods(vec![used(0, Place::AfterTrees, 20.0)]));
    let chunks: Vec<ChunkPos> = (0..4 * 4 * 4)
        .map(|i| chunk(i % 4 - 2, i / 4 % 4 - 1, i / 16 - 2))
        .collect();
    let all = |threads, order: &[usize]| made_by(threads, &terrain, &chunks, order);
    let forward: Vec<usize> = (0..chunks.len()).collect();
    let mixed: Vec<usize> = forward.iter().map(|i| (i * 37 + 11) % 64).collect();
    let one = all(1, &forward);
    assert_eq!(starts.lock().unwrap().len(), 1);
    assert!(one == all(1, &mixed));
    starts.lock().unwrap().clear();
    assert!(one == all(8, &forward));
    assert_eq!(starts.lock().unwrap().len(), 8, "a copy for each thread");
    assert!(one == all(8, &mixed));
}

#[test]
fn the_pool_s_threads_and_inline_jobs_load_the_same_world() {
    let def = woods(vec![used(0, Place::AfterTrees, 20.0)]);
    let [threads, inline] = [Jobs::new(), Jobs::inline()].map(|jobs| {
        let mut world = world(&jobs, vec![declared("test:scattered")], scattered());
        load(&mut world, &def);
        world
    });
    let chunks = || threads.inner().chunks().zip(inline.inner().chunks());
    assert!(chunks().count() > 9);
    assert!(chunks().all(|((a, x), (b, y))| a == b && x.content() == y.content()));
    assert_eq!(
        threads.inner().chunks().count(),
        inline.inner().chunks().count()
    );
}

#[test]
fn a_copy_is_started_for_each_terrain_and_dropped_after_its_source() {
    let code = Code::new(|_, _, _| {});
    let starts = Arc::clone(&code.starts);
    let stages = WorldStages::new(vec![declared("test:idle")], code.into(), 5, &Jobs::inline());
    let with = |value| terrain(&stages, &empty(vec![used(0, Place::AfterTrees, value)]));
    let [a, b] = [with(1.0).generator(), with(2.0).generator()];
    let started = || {
        let starts = starts.lock().unwrap();
        let values = starts.iter().map(|world| world.stages[0].values[0]);
        values.collect::<Vec<_>>()
    };
    for generator in [&a, &a, &b, &b, &a] {
        made(generator, chunk(0, 0, 0)).expect("made");
    }
    assert_eq!(started(), [1.0, 2.0, 1.0]);
    // Held here, by the source and by this thread's copy, the only one.
    assert_eq!(Arc::strong_count(&starts), 3);

    // What each job does first.
    drop_unused_copies();
    assert_eq!(Arc::strong_count(&starts), 3);
    drop((a, b, stages));
    assert_eq!(Arc::strong_count(&starts), 2);
    drop_unused_copies();
    assert_eq!(Arc::strong_count(&starts), 1);
}

#[test]
fn a_copy_that_failed_is_not_used_again() {
    let code = Code::new(|_, _, chunk| {
        if chunk.position().x() == 0 {
            chunk.fill(UNKNOWN);
        }
    });
    let starts = Arc::clone(&code.starts);
    let stages = WorldStages::new(
        vec![declared("test:fails")],
        code.into(),
        5,
        &Jobs::inline(),
    );
    let generator = terrain(&stages, &empty(vec![used(0, Place::AfterTrees, 0.0)])).generator();
    made(&generator, chunk(1, 0, 0)).expect("made");
    let error = made(&generator, chunk(0, 0, 0)).expect_err("an unknown block");
    assert_eq!(error.stage, "test:fails");
    assert!(error.why.contains("block id 5"), "{error}");
    assert_eq!(starts.lock().unwrap().len(), 1);
    made(&generator, chunk(1, 0, 0)).expect("made");
    assert_eq!(starts.lock().unwrap().len(), 2);
}

#[test]
fn a_list_of_stages_that_does_not_fit_is_refused_and_the_stream_stays() {
    let code = Code::new(|_, _, chunk| chunk.fill(STONE));
    let stages = ["test:a", "test:b"].map(declared).to_vec();
    let mut world = world(&Jobs::inline(), stages, code);
    let good = empty(vec![used(0, Place::AfterTrees, 1.0)]);
    load(&mut world, &good);
    let (a, b) = (
        used(0, Place::AfterTrees, 1.0),
        used(1, Place::AfterTrees, 1.0),
    );
    let values = |values: &[f32]| StageUse {
        values: values.to_vec(),
        ..b.clone()
    };
    for (list, refused) in [
        (vec![a.clone(), used(2, Place::AfterTrees, 1.0)], 2),
        (vec![used(255, Place::AfterTrees, 1.0)], 255),
        (
            vec![a.clone(), b.clone(), used(0, Place::BeforeTrees, 2.0)],
            0,
        ),
        (vec![a.clone(), values(&[])], 1),
        (vec![a.clone(), values(&[1.0, 2.0])], 1),
        (vec![a.clone(), values(&[f32::NAN])], 1),
        (vec![a.clone(), values(&[f32::INFINITY])], 1),
    ] {
        assert_eq!(
            world.stream(&empty(list.clone()), &AREA),
            Err(StreamError::Stage(StageId::new(refused))),
            "{list:?}"
        );
    }
    // The request in force is the first still: nothing is asked for again.
    let generated = world.chunks_generated();
    load(&mut world, &good);
    assert_eq!(world.chunks_generated(), generated);

    // A game that declared none has none to list.
    let mut none = WorldState::new(registry(), &Jobs::inline());
    assert_eq!(
        none.stream(&good, &AREA),
        Err(StreamError::Stage(StageId::new(0)))
    );
}

#[test]
fn edits_come_back_with_the_stage_its_version_and_its_values() {
    let edit = WorldPos::new(4, 20, 4);
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    // Opens the files as a game whose stage has `version`, loads `def`, hands
    // the world on, and keeps what changed.
    let mut visit = |version, def: &crate::WorldGenDef, act: &mut dyn FnMut(&mut WorldState)| {
        let stage = StageDef {
            version,
            ..declared("test:scattered")
        };
        let mut world = world(&Jobs::inline(), vec![stage], scattered());
        world.open_save(Save::open(files.clone()).expect("its own files"));
        load(&mut world, def);
        act(&mut world);
        for SaveFile { name, parts } in world.save_changes(Vec::new(), Vec::new()) {
            files.retain(|(held, _)| *held != name);
            files.push((name, parts.concat()));
        }
    };
    let with = |value| woods(vec![used(0, Place::AfterTrees, value)]);
    let none = woods(Vec::new());
    visit(1, &with(8.0), &mut |world| {
        assert_eq!(world.block(edit), AIR);
        world.set_block(edit, BRICK).expect("loaded");
        // Another value and no stage at all are other terrains, in the same
        // run.
        for other in [&with(9.0), &none] {
            load(world, other);
            assert_eq!(world.block(edit), AIR, "{other:?}");
        }
        world.set_block(edit, WOOD).expect("loaded");
        load(world, &with(8.0));
        assert_eq!(world.block(edit), BRICK);
    });
    // And over saves: another version, and the first one back.
    for (version, def, expected) in [
        (2, &with(8.0), AIR),
        (1, &with(8.0), BRICK),
        (1, &with(9.0), AIR),
        (2, &none, WOOD),
        (1, &none, WOOD),
    ] {
        visit(version, def, &mut |world| {
            assert_eq!(world.block(edit), expected, "{version} {def:?}");
        });
    }
}

/// A game of one stage, which writes [`UNKNOWN`] in the chunk `bad`.
#[derive(Debug)]
struct Faulty {
    bad: hive_api::ChunkPos,
    /// By a fill, or else by one block.
    fills: bool,
    /// Whether it gives the code of the stage it declares.
    gives: bool,
    declares: bool,
    /// Given in the second tick.
    order: Option<Fill>,
}

impl Faulty {
    fn at(x: i64) -> Self {
        Self {
            bad: hive_api::ChunkPos::new(x, 0, 0).expect("in range"),
            fills: false,
            gives: true,
            declares: true,
            order: None,
        }
    }
}

impl Game for Faulty {
    fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
        for name in NAMES {
            setup.block(&crate::BlockDef::new(name))?;
        }
        if self.declares {
            setup.stage(declared("test:faulty"))?;
        }
        Ok(())
    }

    fn tick(&mut self, input: &TickInput, world: &mut World) {
        let def = empty(vec![used(0, Place::AfterTrees, 0.0)]);
        world.stream(&def, &AREA).expect("valid");
        if input.tick.0 == 1
            && let Some(order) = &self.order
        {
            world.fill(order).expect("valid");
        }
    }

    fn present(&self, _: &PresentInput, _: &mut Frame) {}

    fn stages(&self) -> Option<Box<dyn Stages>> {
        assert!(self.declares, "asked only for what it declared");
        let (bad, fills) = (self.bad, self.fills);
        let code = Code::new(move |_, _, chunk| {
            if chunk.position() != bad {
                chunk.fill(STONE);
            } else if fills {
                chunk.fill(UNKNOWN);
            } else {
                chunk.set(local(1, 2, 3), UNKNOWN);
            }
        });
        self.gives.then(|| Box::new(code) as Box<dyn Stages>)
    }
}

/// Checks that `runner` is paused by its stage, and that nothing moves it.
fn assert_paused(runner: &mut Runner<Faulty>) {
    let GameFault::Stage { stage, why } = runner.fault().expect("paused").clone() else {
        panic!("a stage: {:?}", runner.fault());
    };
    assert_eq!(stage, "test:faulty");
    assert!(why.contains("block id 5"), "{why}");
    let tick = runner.tick();
    runner.step();
    assert_eq!(runner.frame(Duration::from_secs(1)), 0);
    runner.run_jobs(Duration::MAX);
    assert_eq!(runner.tick(), tick);
    assert!(runner.save().is_empty(), "the last save stands");
}

#[test]
fn a_block_not_declared_pauses_the_game_before_its_next_tick() {
    for fills in [false, true] {
        let game = Faulty {
            fills,
            ..Faulty::at(1)
        };
        let mut runner = Runner::with_jobs(game, TickRate::DEFAULT, Jobs::inline()).unwrap();
        runner.step();
        assert_eq!(runner.fault(), None, "no job has run");
        runner.run_jobs(Duration::MAX);
        // Of the ticks this owes, the first takes the results and none runs.
        assert_eq!(runner.frame(Duration::from_millis(200)), 0);
        assert_eq!(runner.tick().0, 1);
        assert_paused(&mut runner);
        // The chunk did not get in, and is wanted still.
        let bad = WorldPos::new(32, 0, 0);
        assert!(!runner.world().is_loaded(bad), "{fills}");
        // Nothing waits for it for ever.
        runner.finish_loading();
        runner.finish_orders();
        assert!(!runner.world().is_loaded(bad), "{fills}");
    }
}

#[test]
fn finishing_the_load_returns_with_the_fault() {
    // On threads too, where the results come in any order.
    for jobs in [Jobs::inline(), Jobs::new()] {
        let mut runner = Runner::with_jobs(Faulty::at(1), TickRate::DEFAULT, jobs).unwrap();
        runner.step();
        runner.finish_loading();
        assert_paused(&mut runner);
    }
}

#[test]
fn an_order_over_a_chunk_that_cannot_be_made_stays_owed() {
    // Out of the view: two chunks, and the stage fails on the second.
    let order = Fill {
        shape: crate::Shape::Box {
            from: WorldPos::new(20 * 32, 0, 0),
            to: WorldPos::new(21 * 32, 0, 0),
        },
        block: BRICK,
        over: crate::Over::Any,
    };
    let game = Faulty {
        order: Some(order),
        ..Faulty::at(21)
    };
    let mut runner = Runner::with_jobs(game, TickRate::DEFAULT, Jobs::inline()).unwrap();
    runner.step();
    runner.finish_loading();
    runner.step();
    assert_eq!(runner.fault(), None);
    let owed = |runner: &Runner<Faulty>| runner.world().waiting();
    assert_eq!(owed(&runner), 2);
    runner.finish_orders();
    assert_paused(&mut runner);
    // The first was made and got its order; the one that failed is still owed.
    assert_eq!(owed(&runner), 1);
    runner.finish_orders();
    assert_eq!(owed(&runner), 1);
}

#[test]
fn a_game_that_declares_a_stage_must_give_its_code() {
    let without_code = || Faulty {
        gives: false,
        ..Faulty::at(1)
    };
    assert_eq!(
        Runner::new(without_code(), TickRate::DEFAULT).expect_err("refused"),
        SetupError::NoStages
    );
    assert!(matches!(
        Runner::open(without_code(), TickRate::DEFAULT, Vec::new()),
        Err(OpenError::Setup(SetupError::NoStages))
    ));
    // One that declares none is not asked: `Faulty` would panic.
    let none = Faulty {
        declares: false,
        ..Faulty::at(1)
    };
    Runner::new(none, TickRate::DEFAULT).expect("it starts");
}
