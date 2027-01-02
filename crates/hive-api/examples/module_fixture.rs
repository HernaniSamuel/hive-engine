//! A game built as a module, for the tests and benchmarks of hosting one
//! (`hive`, ADR 0033, 0035). They build it with cargo for
//! `wasm32-unknown-unknown`, and some also link it, from this file.
//!
//! Its options choose what it declares and where it fails:
//!
//! | Name | Text |
//! |---|---|
//! | `blocks` | the names of the blocks, with commas, each with `@` and the name of its texture if it has one; default `fixture:stone` |
//! | `textures` | the names of the textures, with commas, each with `=` and the hexadecimal bytes of its file if it is to be decoded; default none |
//! | `sounds` | the names of the sounds, as `textures` has them, the first being the one played; empty for none; default `fixture:step` |
//! | `camera` | `x,y,z`: where `present` puts the camera |
//! | `speed` | `min,max,default` of the parameter `fixture:speed`; default `0,4,1` |
//! | `calls` | the calls to the engine of each tick, default 6 |
//! | `terrain` | any: each tick also streams a flat terrain, of the block of this name or else the first |
//! | `biomes` | the names of the biomes, with commas, each with `=` and the height of its flat ground if it is not -4; each is of the block `terrain` names; default none |
//! | `color` | the red channel of every biome's color; default 1 |
//! | `tree` | the height of the trunk of the tree `fixture:tree`, of the blocks `fixture:wood` and `fixture:leaves`, dense in every biome of `biomes`; default none |
//! | `chop` | `x:y:z` of blocks, with `;`: each tick also writes air at each |
//! | `land` | `biomes`: `terrain` streams the declared biomes instead of hills; `load`: those of [`load`], which are declared with their blocks, after the others |
//! | `view` | `x:y:z:r`: the chunk in the middle of what `terrain` streams, and how far it reaches, in chunks; default `0:0:0:1` |
//! | `ball` | a number: declares the stage `fixture:ball` ([`ball`]) with this version, and `terrain` lists it after the trees; default none |
//! | `ball_radius` | its value, at most 40, the default; `NaN` has the engine refuse the request, which counts |
//! | `ball_block` | the name of the block of the balls, or else the first; default the first; `unknown` is one the game did not declare |
//! | `ball_fails` | `x:y:z`: the chunk the stage panics on; default none |
//! | `trench` | a number: declares the stage `fixture:trench` ([`trench`]) with this version, after the ball, and `terrain` lists it before the trees; default none |
//! | `trench_depth` | its value, 6 by default, and no more by the limit it declares |
//! | `trench_block` | the block of its floor, as `ball_block` has it |
//! | `trench_row` | the row of the 64 of a region that its trench takes, 0 to 63, and not the lowest |
//! | `trench_bytes` | the bytes of each region of its map, which are checked wherever it is read; with fewer than 2 there is no trench |
//! | `trench_far` | any: a trench is where the region to the east says, and in each chunk the stage asks for the ground 40 chunks to the east, and writes a block by it |
//! | `pair` | the names of two blocks, with a comma: declares the stages `fixture:first` and `fixture:second` ([`pair`]), which name them, and `terrain` lists one before the trees and the other after them; default none |
//! | `sea` | a number: the share of the sea the land of biomes has, at level 2, of the blocks `fixture:water`, `fixture:floor` and `fixture:beach`; default no sea |
//! | `sea_unknown` | `water`, `floor` or `beach`: that block of the sea is one the game did not declare |
//! | `panic` | `create`, `init`, `tick`, `present`, `save`, `restore` or `stages`, which is the start of its stages |
//! | `at` | the number of ticks run before `tick`, `present` and `save` panic |
//! | `refuse` | `init` or `restore`: an error of the game's, not a fault |
//! | `bad_ids` | any: each tick also gives the engine ids it did not declare |
//! | `fill` | any: each tick also gives an order of the last block around the block it writes, and two the engine refuses, counted with the ids refused |
//! | `sky` | any: each tick also asks for the sky alone, with no clear color left |
//! | `echo` | a number: the ticks `0`, `2`, `4`, ... ask for it as the echo level, and for what they read back of that level as the shortest echo |
//!
//! The calls of a tick go round writing a block, reading it back, a ray, a box,
//! a sound and a question of whether a chunk is loaded. Tick `n` writes at
//! `(n % 1024, 0, 0)`, so that what each tick did can be seen in the world, and
//! a benchmark of many ticks fills no more than 32 chunks. Its state
//! is the number of ticks it ran and the number of ids refused, a refused
//! stream counting as one. It presents one
//! cube, at (ticks, ticks with the action down, ids refused) and of the size of
//! the parameter.

#[path = "module_fixture/ball.rs"]
pub(crate) mod ball;
#[path = "module_fixture/load.rs"]
mod load;
#[path = "module_fixture/pair.rs"]
pub(crate) mod pair;
#[path = "module_fixture/trench.rs"]
pub(crate) mod trench;

use ball::Ball;
use hive_api::math::Vec3;
use hive_api::{
    ActionId, BiomeDef, BiomeLayout, BlockDef, BlockId, BlockTextures, BoxMove, Button, CHUNK_SIZE,
    ChunkPos, Climate, Color, Crown, CrownShape, Cube, Fill, Frame, Game, Growth, Land, MapRegion,
    Options, Over, ParamId, Place, PresentInput, Ray, RestoreError, SeaDef, Setting, Setup,
    SetupError, Shape, ShapeColumn, SoundDef, SoundId, SoundPlay, StageChunk, StageId, StageUse,
    StageWorld, Stages, StreamArea, TerrainDef, TextureDef, TickInput, TreeDef, World, WorldGenDef,
    WorldPos,
};
use pair::Pair;
use trench::Trench;

/// The fixture game.
#[derive(Debug)]
pub struct Fixture {
    options: Options,
    jump: Option<ActionId>,
    blocks: Vec<BlockId>,
    sound: Option<SoundId>,
    speed_param: Option<ParamId>,
    speed: f32,
    /// The land of [`load`], if the option `land` asks for it.
    load: Option<Land>,
    ball: Option<StageId>,
    trench: Option<StageId>,
    pair: Option<[StageId; 2]>,
    calls: u32,
    /// The ticks run.
    ticks: u64,
    /// The ids the engine refused.
    refused: u64,
    /// The ticks run with the action down.
    jumps: u64,
}

/// The fixture as its options make it.
///
/// # Panics
///
/// If the option `panic` says `create`.
pub fn create(options: &Options) -> Fixture {
    let fixture = Fixture {
        options: options.clone(),
        jump: None,
        blocks: Vec::new(),
        sound: None,
        speed_param: None,
        speed: 0.0,
        load: None,
        ball: None,
        trench: None,
        pair: None,
        calls: options
            .get("calls")
            .and_then(|text| text.parse().ok())
            .unwrap_or(6),
        ticks: 0,
        refused: 0,
        jumps: 0,
    };
    fixture.fail("create");
    fixture
}

/// The name of an entry of `textures` or `sounds`, and the bytes of its file
/// if it gives them.
fn asset(entry: &str) -> (&str, Option<Vec<u8>>) {
    let Some((name, hex)) = entry.split_once('=') else {
        return (entry, None);
    };
    let bytes = (0..hex.len() / 2)
        .filter_map(|at| hex.get(2 * at..2 * at + 2))
        .filter_map(|byte| u8::from_str_radix(byte, 16).ok())
        .collect();
    (name, Some(bytes))
}

/// The code of the stages declared, each under its id.
struct Declared(Vec<(StageId, Box<dyn Stages>)>);

impl Declared {
    fn of(&mut self, stage: StageId) -> &mut dyn Stages {
        let found = self.0.iter_mut().find(|(id, _)| *id == stage);
        &mut *found.expect("the engine runs what was declared").1
    }
}

impl Stages for Declared {
    fn copy(&self) -> Box<dyn Stages> {
        Box::new(Self(
            self.0.iter().map(|(id, code)| (*id, code.copy())).collect(),
        ))
    }

    fn start(&mut self, world: &StageWorld) {
        for (_, code) in &mut self.0 {
            code.start(world);
        }
    }

    fn run(&mut self, stage: StageId, chunk: &mut StageChunk<'_>) {
        self.of(stage).run(stage, chunk);
    }

    fn map(&mut self, stage: StageId, region: &MapRegion<'_>) -> Vec<u8> {
        self.of(stage).map(stage, region)
    }

    fn shape(&mut self, stage: StageId, column: &mut ShapeColumn<'_>) {
        self.of(stage).shape(stage, column);
    }
}

impl Fixture {
    /// Panics if the options ask for it in `entry`, once `at` ticks have run.
    fn fail(&self, entry: &str) {
        let at = self
            .options
            .get("at")
            .and_then(|text| text.parse().ok())
            .unwrap_or(0);
        assert!(
            !(self.options.get("panic") == Some(entry) && self.ticks >= at),
            "the fixture panics in {entry}"
        );
    }

    /// The id of the block `name`, or else of the first.
    fn named(&self, name: &str) -> Option<BlockId> {
        let names = self.options.get("blocks").unwrap_or("fixture:stone");
        names
            .split(',')
            .position(|entry| entry.split('@').next() == Some(name))
            .and_then(|index| self.blocks.get(index))
            .or(self.blocks.first())
            .copied()
    }

    /// The numbers, with `:` between them, of the option `name`.
    fn numbers<const N: usize>(&self, name: &str) -> Option<[i64; N]> {
        let numbers = self.options.get(name)?.split(':');
        let numbers: Result<Vec<i64>, _> = numbers.map(str::parse).collect();
        numbers.ok()?.try_into().ok()
    }

    /// The stages the terrain lists: those that are declared.
    fn listed(&self) -> Vec<StageUse> {
        let listed = |stage: Option<StageId>, place, value: &str, default: f32| {
            let value = self.options.get(value).and_then(|text| text.parse().ok());
            stage.map(|stage| StageUse {
                stage,
                place,
                values: vec![value.unwrap_or(default)],
            })
        };
        let pair = self.pair.into_iter().flat_map(|[first, second]| {
            [(first, Place::BeforeTrees), (second, Place::AfterTrees)].map(|(stage, place)| {
                StageUse {
                    stage,
                    place,
                    values: Vec::new(),
                }
            })
        });
        [
            listed(self.ball, Place::AfterTrees, "ball_radius", 40.0),
            listed(
                self.trench,
                Place::BeforeTrees,
                "trench_depth",
                trench::DEPTH.into(),
            ),
        ]
        .into_iter()
        .flatten()
        .chain(pair)
        .collect()
    }

    /// The block the option `name` gives a stage: one of the game's, the first
    /// by default, or one it did not declare.
    fn stage_block(&self, name: &str) -> BlockId {
        match self.options.get(name).unwrap_or_default() {
            "unknown" => BlockId::new(999),
            name => self.named(name).unwrap_or(BlockId::AIR),
        }
    }

    /// The chunks the terrain is streamed around.
    fn area(&self) -> StreamArea {
        let [x, y, z, radius] = self.numbers("view").unwrap_or([0, 0, 0, 1]);
        let side = i64::from(CHUNK_SIZE);
        StreamArea {
            center: WorldPos::new(x * side, y * side, z * side),
            radius: radius as u32,
        }
    }

    /// Flat ground at `height`, all of `block`.
    fn flat(block: BlockId, height: f32) -> TerrainDef {
        TerrainDef {
            base_height: height,
            amplitude: 0.0,
            wavelength: 64.0,
            octaves: 1,
            roughness: 0.5,
            soil_depth: 0,
            surface: block,
            soil: block,
            rock: block,
        }
    }

    /// Declares the biomes of the option `biomes`, evenly spread in
    /// temperature.
    fn declare_biomes(&self, setup: &mut Setup) -> Result<(), SetupError> {
        let Some(entries) = self.options.get("biomes") else {
            return Ok(());
        };
        let block = self.named(self.options.get("terrain").unwrap_or_default());
        let red = self.options.get("color").and_then(|text| text.parse().ok());
        let count = entries.split(',').count() as f32;
        for (index, entry) in entries.split(',').enumerate() {
            let (name, height) = entry.split_once('=').unwrap_or((entry, "-4"));
            setup.biome(BiomeDef {
                name: name.to_owned(),
                color: Color {
                    r: red.unwrap_or(1.0),
                    g: 0.0,
                    b: 0.0,
                },
                climate: Climate {
                    temperature: index as f32 / count,
                    humidity: 0.5,
                },
                land: Self::flat(
                    block.unwrap_or(BlockId::AIR),
                    height.parse().unwrap_or(f32::NAN),
                ),
                high: None,
            })?;
        }
        Ok(())
    }

    /// Declares, if the option `tree` gives its trunk's height, a tree of the
    /// blocks `fixture:wood` and `fixture:leaves`, dense in every biome of the
    /// option `biomes`.
    fn declare_tree(&self, setup: &mut Setup) -> Result<(), SetupError> {
        let Some(height) = self.options.get("tree").and_then(|text| text.parse().ok()) else {
            return Ok(());
        };
        let block = |name| self.named(name).unwrap_or(BlockId::AIR);
        let biomes = self.options.get("biomes").unwrap_or_default();
        setup.tree(TreeDef {
            name: "fixture:tree".to_owned(),
            trunk: block("fixture:wood"),
            height: [height, height],
            crown: Some(Crown {
                leaves: block("fixture:leaves"),
                shape: CrownShape::Ball { radius: 3 },
            }),
            spacing: 5,
            on: Vec::new(),
            grows: biomes
                .split(',')
                .map(|entry| Growth {
                    biome: entry
                        .split_once('=')
                        .map_or(entry, |(name, _)| name)
                        .to_owned(),
                    density: 64.0,
                })
                .collect(),
        })
    }

    /// Writes air, every tick, at each block `x:y:z` of the option `chop`.
    fn chop(&self, world: &mut World) {
        let blocks = self.options.get("chop").unwrap_or_default();
        for entry in blocks.split(';').filter(|entry| !entry.is_empty()) {
            let mut numbers = entry.split(':').filter_map(|text| text.parse().ok());
            if let (Some(x), Some(y), Some(z)) = (numbers.next(), numbers.next(), numbers.next()) {
                // Refused until the stream has loaded it.
                let _ = world.set_block(WorldPos::new(x, y, z), BlockId::AIR);
            }
        }
    }

    /// The sea the option `sea` asks for, if any.
    fn sea(&self) -> Option<SeaDef> {
        let share = self.options.get("sea")?.parse().ok()?;
        let block = |name: &str| {
            if self.options.get("sea_unknown") == Some(name) {
                BlockId::new(999)
            } else {
                self.named(&format!("fixture:{name}"))
                    .unwrap_or(BlockId::AIR)
            }
        };
        Some(SeaDef {
            level: 2.0,
            share,
            // The smallest the engine takes, so that the area the fixture
            // streams has both sea and land.
            size: 64.0,
            coast: 16.0,
            depth: 6.0,
            beach_height: 1,
            water: block("water"),
            floor: block("floor"),
            beach: block("beach"),
        })
    }

    /// An order over the air around the block this tick writes, then one with
    /// a block the game did not declare and one too large, which count as
    /// refused.
    fn order(&mut self, world: &mut World) {
        let at = WorldPos::new((self.ticks % 1024) as i64, 0, 0);
        let mut fill = Fill {
            shape: Shape::Ball {
                center: at,
                radius: 2,
            },
            block: self.blocks.last().copied().unwrap_or(BlockId::AIR),
            over: Over::Only(vec![BlockId::AIR]),
        };
        // Before the stream has loaded them, nothing is written.
        let _ = world.fill(&fill);
        fill.over = Over::Except(vec![BlockId::new(999)]);
        self.refused += u64::from(world.fill(&fill).is_err());
        fill.over = Over::Any;
        fill.shape = Shape::Ball {
            center: at,
            radius: u32::MAX,
        };
        self.refused += u64::from(world.fill(&fill).is_err());
    }

    /// The `call`th call to the engine of a tick.
    fn call(&self, call: u32, world: &mut World) {
        let x = self.ticks % 1024;
        let at = WorldPos::new(x as i64, 0, 0);
        let stone = self.blocks.first().copied().unwrap_or(BlockId::AIR);
        let above = Vec3::new(x as f32 + 0.5, 3.0, 0.5);
        match call % 6 {
            // Before the stream has loaded it, a write is refused, which is
            // nothing to this game.
            0 => {
                let _ = world.set_block(at, stone);
            }
            1 => {
                world.block(at);
            }
            2 => {
                world.raycast(&Ray {
                    origin: above,
                    direction: Vec3::NEG_Y,
                    reach: 8.0,
                });
            }
            3 => {
                world.move_box(&BoxMove {
                    position: above,
                    size: Vec3::ONE,
                    motion: Vec3::NEG_Y,
                });
            }
            4 => {
                if let Some(sound) = self.sound {
                    let _ = world.play_sound(&SoundPlay {
                        sound,
                        position: above,
                        volume: 1.0,
                        pitch: 1.0,
                    });
                }
            }
            _ => {
                world.is_loaded(at);
            }
        }
    }
}

impl Game for Fixture {
    fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
        self.fail("init");
        self.jump = Some(setup.action("fixture:jump", Button::Space)?);
        let mut speed = self
            .options
            .get("speed")
            .unwrap_or("0,4,1")
            .split(',')
            .map(|number| number.parse().unwrap_or(f32::NAN));
        let [min, max, default] = [(); 3].map(|()| speed.next().unwrap_or(f32::NAN));
        self.speed_param = Some(setup.param("fixture:speed", min..=max, default)?);
        self.speed = default;
        let mut textures = Vec::new();
        if let Some(names) = self.options.get("textures") {
            for entry in names.split(',') {
                let (name, file) = asset(entry);
                let id = setup.texture(&TextureDef {
                    name: name.to_owned(),
                    png: file.unwrap_or_else(|| name.as_bytes().to_vec()),
                    path: None,
                })?;
                textures.push((name, id));
            }
        }
        let names = self.options.get("blocks").unwrap_or("fixture:stone");
        for entry in names.split(',') {
            let (name, texture) = entry.split_once('@').unwrap_or((entry, ""));
            let mut def = BlockDef::new(name);
            def.textures = textures
                .iter()
                .find(|&&(declared, _)| declared == texture)
                .map(|&(_, id)| BlockTextures::all(id));
            self.blocks.push(setup.block(&def)?);
        }
        self.declare_biomes(setup)?;
        self.declare_tree(setup)?;
        if self.options.get("land") == Some("load") {
            self.load = Some(load::declare(setup)?);
        }
        if let Some(version) = self.options.get("ball").and_then(|text| text.parse().ok()) {
            self.ball = Some(setup.stage(ball::declaration(version))?);
        }
        if let Some(version) = self
            .options
            .get("trench")
            .and_then(|text| text.parse().ok())
        {
            self.trench = Some(setup.stage(trench::declaration(version))?);
        }
        if self.options.get("pair").is_some() {
            let [first, second] = pair::declarations();
            self.pair = Some([setup.stage(first)?, setup.stage(second)?]);
        }
        let names = self.options.get("sounds").unwrap_or("fixture:step");
        for entry in names.split(',').filter(|entry| !entry.is_empty()) {
            let (name, file) = asset(entry);
            let id = setup.sound(&SoundDef {
                name: name.to_owned(),
                wav: file.unwrap_or_default(),
            })?;
            self.sound.get_or_insert(id);
        }
        if self.options.get("refuse") == Some("init") {
            setup.action("fixture:jump", Button::Enter)?;
        }
        Ok(())
    }

    fn tick(&mut self, input: &TickInput, world: &mut World) {
        if let Some(speed) = self.speed_param.and_then(|id| input.param(id)) {
            self.speed = speed;
        }
        for call in 0..self.calls {
            self.call(call, world);
        }
        if self.options.get("fill").is_some() {
            self.order(world);
        }
        self.chop(world);
        if let Some(name) = self.options.get("terrain")
            && let Some(stone) = self.named(name)
        {
            let land = if let Some(land) = self.load {
                land
            } else if self.options.get("land") == Some("biomes") {
                Land::Biomes(BiomeLayout {
                    size: 64.0,
                    blend: 0.01,
                    trees: 1.0,
                    sea: self.sea(),
                })
            } else {
                Land::Hills(Self::flat(stone, -4.0))
            };
            let asked = world.stream(
                &WorldGenDef {
                    seed: if self.load.is_some() { load::SEED } else { 1 },
                    land,
                    stages: self.listed(),
                },
                &self.area(),
            );
            self.refused += u64::from(asked.is_err());
        }
        if self.options.get("bad_ids").is_some() {
            let pos = WorldPos::new(0, 1, 0);
            if world.set_block(pos, BlockId::new(999)).is_err() {
                self.refused += 1;
            }
            let play = SoundPlay {
                sound: SoundId::new(999),
                position: Vec3::ZERO,
                volume: 1.0,
                pitch: 1.0,
            };
            if world.play_sound(&play).is_err() {
                self.refused += 1;
            }
        }
        if self.ticks.is_multiple_of(2)
            && let Some(level) = self.options.get("echo").and_then(|text| text.parse().ok())
            && world.set_setting(Setting::EchoLevel, level).is_ok()
        {
            let heard = world.setting(Setting::EchoLevel);
            let _ = world.set_setting(Setting::EchoShortest, heard);
        }
        if self.options.get("sky").is_some() {
            let _ = world.set_setting(Setting::SkyAmount, 1.0);
        }
        if self.jump.is_some_and(|jump| input.down(jump)) {
            self.jumps += 1;
        }
        // After the writes: a failed tick keeps what it had written.
        self.fail("tick");
        self.ticks += 1;
    }

    fn present(&self, input: &PresentInput, frame: &mut Frame) {
        self.fail("present");
        frame.clear_color.r = input.alpha;
        if let Some(position) = self.options.get("camera") {
            let mut parts = position.split(',').map(|part| part.parse().unwrap_or(0.0));
            frame.camera.position = Vec3::from_array([(); 3].map(|()| parts.next().unwrap_or(0.0)));
        }
        frame.cubes.push(Cube {
            center: Vec3::new(self.ticks as f32, self.jumps as f32, self.refused as f32),
            size: self.speed,
            color: frame.clear_color,
        });
    }

    fn stages(&self) -> Option<Box<dyn Stages>> {
        let number = |name| -> Option<usize> { self.options.get(name)?.parse().ok() };
        let ball = self.ball.map(|id| {
            let code = Ball {
                id,
                block: self.stage_block("ball_block"),
                fails: self
                    .numbers("ball_fails")
                    .and_then(|[x, y, z]| ChunkPos::new(x, y, z)),
                fails_to_start: self.options.get("panic") == Some("stages"),
                world: None,
            };
            (id, Box::new(code) as Box<dyn Stages>)
        });
        let trench = self.trench.map(|id| {
            let code = Trench {
                id,
                block: self.stage_block("trench_block"),
                row: number("trench_row").map(|row| row as u8),
                bytes: number("trench_bytes"),
                far: self.options.get("trench_far").is_some(),
                world: None,
            };
            (id, Box::new(code) as Box<dyn Stages>)
        });
        let names = self.options.get("pair").unwrap_or_default();
        let (paving, other) = names.split_once(',').unwrap_or_default();
        let blocks = [paving, other].map(|name| self.named(name).unwrap_or(BlockId::AIR));
        let pair = self.pair.into_iter().flat_map(|[first, second]| {
            let code = Pair { first, blocks };
            [first, second].map(|id| (id, Box::new(code.clone()) as Box<dyn Stages>))
        });
        let declared: Vec<_> = [ball, trench].into_iter().flatten().chain(pair).collect();
        (!declared.is_empty()).then(|| Box::new(Declared(declared)) as Box<dyn Stages>)
    }

    fn save(&self, out: &mut Vec<u8>) {
        self.fail("save");
        out.extend_from_slice(&self.ticks.to_le_bytes());
        out.extend_from_slice(&self.refused.to_le_bytes());
    }

    fn restore(&mut self, saved: &[u8]) -> Result<(), RestoreError> {
        self.fail("restore");
        if self.options.get("refuse") == Some("restore") {
            return Err(RestoreError("the fixture refuses".to_owned()));
        }
        let Some((ticks, refused)) = saved.split_first_chunk::<8>() else {
            return Err(RestoreError(format!("{} bytes", saved.len())));
        };
        self.ticks = u64::from_le_bytes(*ticks);
        self.refused = refused.try_into().map_or(0, u64::from_le_bytes);
        Ok(())
    }
}

hive_api::module!(create);
