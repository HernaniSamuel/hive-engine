//! A game played through the bytes and [`dispatch`] against the same game
//! linked to its host, and the same of a stage, over each of its three hosts,
//! and [`dispatch_stage`].

use std::cell::RefCell;
use std::collections::BTreeMap;

use glam::{Vec2, Vec3};

use super::Remote;
use crate::stage::MAX_PART;
use crate::wire::{Wire, WireError};
use crate::{
    ActionId, BiomeDef, BiomeLayout, BlockDef, BlockId, BlockTextures, BoxMove, Button,
    ChunkGround, ChunkPos, Climate, Color, Cube, Declarations, EditError, Fill, FillError, Frame,
    Game, Grid, Ground, Host, KnownNames, Land, LocalPos, Look, MapHost, MapPart, MapRegion,
    MoveStart, Moved, Op, Options, Over, ParamId, PlayError, PresentInput, Ray, RayHit,
    RestoreError, Setting, SettingError, Setup, SetupError, Shape, ShapeColumn, ShapeHost,
    SoundDef, SoundId, SoundPlay, StageChunk, StageHost, StageOp, StageOpError, StageWork,
    StreamArea, StreamError, Target, TerrainDef, TextureDef, Tick, TickInput, TickRate, World,
    WorldGenDef, WorldPos, dispatch, dispatch_stage,
};

/// An engine of a few rules: ground below 0, chunks loaded within 64 blocks of
/// the origin on x, and the refusals of the real one.
#[derive(Debug, Default, PartialEq)]
struct Toy {
    blocks: BTreeMap<(i64, i64, i64), BlockId>,
    declared_blocks: usize,
    declared_sounds: usize,
    declared_biomes: usize,
    /// The orders taken, in their order.
    orders: Vec<Fill>,
    streamed: Vec<(u64, u32)>,
    sounds: Vec<(usize, [u32; 3])>,
    /// The bits of the values asked for.
    settings: BTreeMap<usize, u32>,
}

impl Toy {
    fn new(declared: &Declarations) -> Self {
        Self {
            // `hive:air` is not declared.
            declared_blocks: declared.blocks.len() + 1,
            declared_sounds: declared.sounds.len(),
            declared_biomes: declared.biomes.len(),
            ..Self::default()
        }
    }
}

impl Host for Toy {
    fn block(&self, pos: WorldPos) -> BlockId {
        let ground = if pos.y < 0 {
            BlockId::new(1)
        } else {
            BlockId::AIR
        };
        *self.blocks.get(&(pos.x, pos.y, pos.z)).unwrap_or(&ground)
    }

    fn set_blocks(&mut self, edits: &[(WorldPos, BlockId)]) -> Result<(), EditError> {
        for &(pos, id) in edits {
            if id.index() >= self.declared_blocks {
                return Err(EditError::UnknownBlock(id));
            }
            if !self.is_loaded(pos) {
                return Err(EditError::NotLoaded(pos));
            }
        }
        for &(pos, id) in edits {
            self.blocks.insert((pos.x, pos.y, pos.z), id);
        }
        Ok(())
    }

    fn fill(&mut self, fill: &Fill) -> Result<(), FillError> {
        let listed = match &fill.over {
            Over::Any => &[][..],
            Over::Only(blocks) | Over::Except(blocks) => blocks,
        };
        for &id in listed.iter().chain([&fill.block]) {
            if id.index() >= self.declared_blocks {
                return Err(FillError::UnknownBlock(id));
            }
        }
        if matches!(fill.shape, Shape::Ball { radius, .. } if radius > 128) {
            return Err(FillError::TooLarge);
        }
        self.orders.push(fill.clone());
        Ok(())
    }

    fn is_loaded(&self, pos: WorldPos) -> bool {
        pos.x.unsigned_abs() < 64
    }

    fn raycast(&self, ray: &Ray) -> Option<RayHit> {
        if !(ray.origin.is_finite() && ray.direction.is_finite()) {
            return None;
        }
        let direction = ray.direction.try_normalize()?;
        let mut before = None;
        let mut distance = 0.0;
        while distance <= ray.reach.min(32.0) {
            let at = (ray.origin + direction * distance).floor();
            let block = WorldPos::new(at.x as i64, at.y as i64, at.z as i64);
            if self.block(block) != BlockId::AIR {
                return Some(RayHit {
                    block,
                    before,
                    distance,
                });
            }
            before = Some(block);
            distance += 0.25;
        }
        None
    }

    fn move_box(&mut self, request: &BoxMove) -> Moved {
        let valid = request.position.is_finite() && request.motion.is_finite();
        let mut position = request.position;
        if valid {
            position += request.motion;
        }
        let on_ground = valid && position.y <= 0.0;
        if on_ground {
            position.y = 0.0;
        }
        Moved {
            position,
            stopped_x: false,
            stopped_y: on_ground,
            stopped_z: false,
            on_ground,
            start: if valid {
                MoveStart::Free
            } else {
                MoveStart::Invalid
            },
        }
    }

    fn stream(&mut self, def: &WorldGenDef, area: &StreamArea) -> Result<(), StreamError> {
        match def.land {
            Land::Hills(terrain) => {
                for id in [terrain.surface, terrain.soil, terrain.rock] {
                    if id.index() >= self.declared_blocks {
                        return Err(StreamError::UnknownBlock(id));
                    }
                }
            }
            Land::Biomes(_) if self.declared_biomes == 0 => return Err(StreamError::NoBiomes),
            Land::Biomes(_) | Land::Empty => {}
        }
        if area.radius > 16 {
            return Err(StreamError::RadiusTooLarge);
        }
        self.streamed.push((def.seed, area.radius));
        Ok(())
    }

    fn play_sound(&mut self, play: &SoundPlay) -> Result<(), PlayError> {
        if play.sound.index() >= self.declared_sounds {
            return Err(PlayError::UnknownSound(play.sound));
        }
        if !(play.position.is_finite() && play.volume.is_finite() && play.pitch.is_finite()) {
            return Err(PlayError::NotFinite);
        }
        self.sounds.push((
            play.sound.index(),
            play.position.to_array().map(f32::to_bits),
        ));
        Ok(())
    }

    fn setting(&self, setting: Setting) -> f32 {
        self.settings
            .get(&(setting as usize))
            .map_or(setting.default_value(), |&bits| f32::from_bits(bits))
    }

    fn set_settings(&mut self, values: &[(Setting, f32)]) -> Result<(), SettingError> {
        if let Some(&(setting, _)) = values.iter().find(|(_, value)| !value.is_finite()) {
            return Err(SettingError::NotFinite(setting));
        }
        for &(setting, value) in values {
            self.settings.insert(setting as usize, value.to_bits());
        }
        Ok(())
    }
}

/// A game that uses every operation, good and refused, and writes down what
/// each one answered.
struct Walker {
    jump: Option<ActionId>,
    speed_param: Option<ParamId>,
    stone: BlockId,
    step: Option<SoundId>,
    speed: f32,
    position: Vec3,
    look: Vec2,
    answers: Vec<String>,
}

impl Walker {
    fn from_options(options: &Options) -> Self {
        let height = options.get("height").and_then(|text| text.parse().ok());
        Self {
            jump: None,
            speed_param: None,
            stone: BlockId::AIR,
            step: None,
            speed: 1.0,
            position: Vec3::new(0.5, height.unwrap_or(0.0), 0.5),
            look: Vec2::ZERO,
            answers: Vec::new(),
        }
    }

    /// Orders around `feet`: one taken and two refused.
    fn order(&mut self, feet: WorldPos, world: &mut World) {
        let order = Fill {
            shape: Shape::Ball {
                center: feet,
                radius: 3,
            },
            block: BlockId::AIR,
            over: Over::Except(vec![BlockId::AIR, self.stone]),
        };
        self.answer(world.fill(&order));
        self.answer(world.fill(&Fill {
            shape: Shape::Box {
                from: feet,
                to: WorldPos::new(i64::MIN, 0, i64::MAX),
            },
            block: self.stone,
            over: Over::Only(vec![BlockId::new(600)]),
        }));
        self.answer(world.fill(&Fill {
            shape: Shape::Ball {
                center: feet,
                radius: 129,
            },
            ..order
        }));
    }

    /// Asks for hills, then refused: a radius too large and an unknown block;
    /// then for the biomes.
    fn ask_terrain(&mut self, seed: u64, feet: WorldPos, world: &mut World) {
        let terrain = TerrainDef {
            base_height: 1.0,
            amplitude: 2.0,
            wavelength: 3.0,
            octaves: 4,
            roughness: 0.5,
            soil_depth: 2,
            surface: self.stone,
            soil: self.stone,
            rock: self.stone,
        };
        let def = WorldGenDef {
            seed,
            land: Land::Hills(terrain),
            stages: Vec::new(),
        };
        let area = StreamArea {
            center: feet,
            radius: 4,
        };
        self.answer(world.stream(&def, &area));
        self.answer(world.stream(&def, &StreamArea { radius: 99, ..area }));
        let unknown = WorldGenDef {
            land: Land::Hills(TerrainDef {
                rock: BlockId::new(500),
                ..terrain
            }),
            ..def.clone()
        };
        self.answer(world.stream(&unknown, &area));
        let biomes = WorldGenDef {
            land: Land::Biomes(BiomeLayout {
                size: 1024.0,
                blend: 0.12,
                trees: 0.5,
                sea: None,
            }),
            ..def
        };
        self.answer(world.stream(&biomes, &area));
    }

    fn answer(&mut self, what: impl std::fmt::Debug) {
        self.answers.push(format!("{what:?}"));
    }
}

impl Game for Walker {
    fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
        self.jump = Some(setup.action("test:jump", Button::Space)?);
        self.speed_param = Some(setup.param("test:speed", 0.0..=4.0, 1.0)?);
        let texture = setup.texture(&TextureDef {
            name: "test:stone".to_owned(),
            png: vec![1, 2, 3],
            path: None,
        })?;
        self.stone = setup.block(&BlockDef {
            textures: Some(BlockTextures::all(texture)),
            ..BlockDef::new("test:stone")
        })?;
        self.step = Some(setup.sound(&SoundDef {
            name: "test:step".to_owned(),
            wav: vec![4, 5],
        })?);
        setup.biome(BiomeDef {
            name: "test:plains".to_owned(),
            color: Color::default(),
            climate: Climate {
                temperature: 0.5,
                humidity: 0.5,
            },
            land: TerrainDef {
                base_height: 1.0,
                amplitude: 0.0,
                wavelength: 64.0,
                octaves: 1,
                roughness: 0.5,
                soil_depth: 1,
                surface: self.stone,
                soil: self.stone,
                rock: self.stone,
            },
            high: None,
        })?;
        Ok(())
    }

    fn tick(&mut self, input: &TickInput, world: &mut World) {
        if let Some(value) = self.speed_param.and_then(|id| input.param(id)) {
            self.speed = value;
        }
        self.look += input.look.delta();
        let jumping = self.jump.is_some_and(|id| input.down(id));
        let motion = Vec3::new(self.speed * 0.5, if jumping { 1.0 } else { -0.5 }, 0.0);
        let moved = world.move_box(&BoxMove {
            position: self.position,
            size: Vec3::ONE,
            motion,
        });
        self.position = moved.position;
        self.answer(moved);

        let feet = WorldPos::new(self.position.x.floor() as i64, -1, 0);
        self.answer(world.block(feet));
        self.answer(world.is_loaded(feet));
        self.answer(world.raycast(&Ray {
            origin: self.position + Vec3::Y * 2.0,
            direction: Vec3::NEG_Y,
            reach: 8.0,
        }));
        self.answer(world.set_block(feet, BlockId::AIR));
        self.answer(world.set_blocks(&[(WorldPos::new(0, 3, 0), self.stone)]));
        // An id no one declared, a chunk not loaded and odd numbers.
        self.answer(world.set_block(feet, BlockId::new(999)));
        self.answer(world.set_block(WorldPos::new(i64::MIN, 0, i64::MAX), self.stone));
        self.answer(world.raycast(&Ray {
            origin: Vec3::NAN,
            direction: Vec3::X,
            reach: f32::INFINITY,
        }));
        self.answer(world.move_box(&BoxMove {
            position: Vec3::splat(f32::NAN),
            size: Vec3::ONE,
            motion: Vec3::ZERO,
        }));

        self.order(feet, world);

        self.ask_terrain(input.tick.0, feet, world);

        let play = SoundPlay {
            sound: self.step.expect("declared in init"),
            position: self.position,
            volume: 1.0,
            pitch: 1.0,
        };
        self.answer(world.play_sound(&play));
        self.answer(world.play_sound(&SoundPlay {
            sound: SoundId::new(7),
            ..play
        }));
        self.answer(world.play_sound(&SoundPlay {
            volume: f32::NAN,
            ..play
        }));

        // A read before and after a write, a setting twice in a batch and a
        // batch refused whole.
        let level = Setting::EchoLevel;
        self.answer(world.setting(level));
        self.answer(world.set_setting(level, 1.0 + input.tick.0 as f32 / 64.0));
        self.answer(world.setting(level));
        self.answer(world.set_settings(&[
            (Setting::GameVolume, 0.25),
            (Setting::SaveInterval, 9.0),
            (Setting::GameVolume, 0.5),
        ]));
        self.answer(world.set_settings(&[
            (Setting::MuffledLevel, 0.1),
            (Setting::EchoShortest, f32::NAN),
            (Setting::EchoPerMetre, f32::INFINITY),
        ]));
        for setting in Setting::ALL {
            self.answer(world.setting(setting));
        }
    }

    fn present(&self, input: &PresentInput, frame: &mut Frame) {
        frame.clear_color.r = input.alpha;
        frame.camera.position = self.position;
        frame.camera.fov_y = self.look.x + input.look.delta().x;
        frame.cubes.push(Cube {
            center: self.position,
            size: self.speed,
            color: Color::default(),
        });
        frame.target = Some(Target {
            reach: 5.0,
            color: Color::default(),
        });
        frame.crosshair = Some(Color::from_srgb(1.0, 1.0, 1.0));
    }

    fn save(&self, out: &mut Vec<u8>) {
        out.extend(
            self.position
                .to_array()
                .iter()
                .flat_map(|v| v.to_le_bytes()),
        );
    }

    fn restore(&mut self, saved: &[u8]) -> Result<(), RestoreError> {
        let &[x0, x1, x2, x3, y0, y1, y2, y3, z0, z1, z2, z3] = saved else {
            return Err(RestoreError(format!("{} bytes", saved.len())));
        };
        self.position = Vec3::new(
            f32::from_le_bytes([x0, x1, x2, x3]),
            f32::from_le_bytes([y0, y1, y2, y3]),
            f32::from_le_bytes([z0, z1, z2, z3]),
        );
        Ok(())
    }
}

/// What a value becomes on the other side: encoded and decoded again.
fn across<T: Wire>(value: &T) -> T {
    let mut bytes = Vec::new();
    value.encode(&mut bytes);
    T::decode(&bytes).expect("it decodes")
}

fn inputs(walker: &Walker) -> Vec<TickInput> {
    let (jump, speed) = (walker.jump.unwrap(), walker.speed_param.unwrap());
    (0..20)
        .map(|tick| {
            let mut input = TickInput {
                tick: Tick(tick),
                look: Look::new(Vec2::new(tick as f32, -1.0)),
                ..TickInput::default()
            };
            if tick % 7 < 3 {
                input.down.insert(jump);
            }
            if tick == 0 || tick == 9 {
                input.params.set(speed, 1.0 + tick as f32 / 4.0);
            }
            input
        })
        .collect()
}

const PRESENT: PresentInput = PresentInput {
    alpha: 0.25,
    look: Look::ZERO,
};

/// Runs a tick of the module's side: the game, over a host that is at the end of
/// the bytes.
fn hosted_tick(game: &mut Walker, input: &TickInput, engine: &mut Toy) {
    let mut remote = Remote::new(|op: Op, request: &[u8], reply: &mut Vec<u8>| {
        dispatch(op, request, engine, reply).expect("the request decodes");
        assert!(reply.len() <= op.max_reply(), "{op:?}: {}", reply.len());
    });
    game.tick(&across(input), &mut World::new(&mut remote));
}

#[test]
fn a_game_played_through_dispatch_matches_the_linked_one() {
    let options = Options::new().with("height", "3");
    let rate = TickRate::DEFAULT;

    let mut linked = Walker::from_options(&options);
    let mut setup = Setup::new(rate);
    linked.init(&mut setup).unwrap();
    let declared = setup.into_declarations();

    // `hive_init`: the options, the rate and the known names go in, the
    // declarations come out.
    let (options, (rate, known)): (Options, (TickRate, KnownNames)) =
        across(&(options, (rate, KnownNames::default())));
    let mut hosted = Walker::from_options(&options);
    let mut setup = Setup::with_known(rate, &known);
    let result = hosted.init(&mut setup).map(|()| setup.into_declarations());
    let sent: Result<Declarations, SetupError> = across(&result);
    assert_eq!(sent, Ok(declared.clone()));

    let mut linked_engine = Toy::new(&declared);
    let mut hosted_engine = Toy::new(&sent.unwrap());
    for input in inputs(&linked) {
        linked.tick(&input, &mut World::new(&mut linked_engine));
        hosted_tick(&mut hosted, &input, &mut hosted_engine);

        let mut expected = Frame::default();
        linked.present(&PRESENT, &mut expected);
        let mut frame = Frame::default();
        hosted.present(&across(&PRESENT), &mut frame);
        assert_eq!(across(&frame), expected, "tick {}", input.tick.0);
    }

    assert_eq!(hosted.answers, linked.answers);
    assert_eq!(hosted_engine, linked_engine);
    // The scenario did reach the refusals it is meant to carry.
    for refused in [
        "UnknownBlock(BlockId(999))",
        "NotLoaded",
        "RadiusTooLarge",
        "Ok(())",
        "UnknownBlock(BlockId(500))",
        "UnknownBlock(BlockId(600))",
        "TooLarge",
        "UnknownSound",
        "NotFinite",
        "NotFinite(EchoShortest)",
        "Invalid",
    ] {
        assert!(
            linked.answers.iter().any(|a| a.contains(refused)),
            "{refused}"
        );
    }
    assert!(!linked_engine.sounds.is_empty() && !linked_engine.blocks.is_empty());
    assert!(!linked_engine.orders.is_empty());

    // The state crosses as the bytes it is, and the result of taking it back.
    let mut state = Vec::new();
    hosted.save(&mut state);
    let mut next = Walker::from_options(&Options::new());
    assert_eq!(across(&next.restore(&state)), Ok(()));
    assert_eq!(next.position, linked.position);
    let refused: Result<(), RestoreError> = across(&next.restore(&state[1..]));
    assert_eq!(refused, Err(RestoreError("11 bytes".to_owned())));
}

#[test]
fn a_request_that_is_not_the_arguments_leaves_the_host_alone() {
    let mut host = Toy {
        declared_blocks: 2,
        declared_sounds: 1,
        ..Toy::default()
    };
    let mut reply = vec![9];
    for op in Op::ALL {
        // 127 is no setting, and too short for every other request.
        for request in [&[][..], &[0x7F], &[0xFF; 200]] {
            assert!(
                dispatch(op, request, &mut host, &mut reply).is_err(),
                "{op:?} {request:?}"
            );
            assert!(reply.is_empty());
        }
    }
    assert_eq!(
        host,
        Toy {
            declared_blocks: 2,
            declared_sounds: 1,
            ..Toy::default()
        }
    );
}

#[test]
fn the_imports_have_these_names_and_numbers() {
    let names: Vec<&str> = Op::ALL.iter().map(|op| op.name()).collect();
    assert_eq!(
        names,
        [
            "block",
            "set_blocks",
            "is_loaded",
            "raycast",
            "move_box",
            "stream",
            "play_sound",
            "setting",
            "set_settings",
            "fill"
        ]
    );
    for (number, op) in Op::ALL.into_iter().enumerate() {
        assert_eq!(op as usize, number);
    }
}

#[test]
fn the_largest_reply_of_each_operation_is_its_maximum() {
    fn len<T: Wire>(value: &T) -> usize {
        let mut bytes = Vec::new();
        value.encode(&mut bytes);
        bytes.len()
    }
    let pos = WorldPos::new(1, 2, 3);
    let id = BlockId::new(1);
    let largest = [
        len(&id),
        len(&Err::<(), _>(EditError::NotLoaded(pos))),
        len(&true),
        len(&Some(RayHit {
            block: pos,
            before: Some(pos),
            distance: 1.0,
        })),
        len(&Moved {
            position: Vec3::ZERO,
            stopped_x: true,
            stopped_y: true,
            stopped_z: true,
            on_ground: true,
            start: MoveStart::Invalid,
        }),
        len(&Err::<(), _>(StreamError::UnknownBlock(id))),
        len(&Err::<(), _>(PlayError::UnknownSound(SoundId::new(1)))),
        len(&1.0_f32),
        len(&Err::<(), _>(SettingError::NotFinite(
            Setting::SaveInterval,
        ))),
        len(&Err::<(), _>(FillError::UnknownBlock(id))),
    ];
    assert_eq!(largest, Op::ALL.map(Op::max_reply));
}

/// The land under a stage: a slope up to the east with a pool, ids that say
/// where a block is, and a map of regions whose length `region` gives.
struct Hill;

/// The region `(dx, dz)` of [`Hill`]'s map: as many bytes as the first number
/// says, none to the south, up to what the engine takes.
fn region(dx: i32, dz: i32) -> Option<Vec<u8>> {
    let len = [0, 1, MAX_PART, MAX_PART + 1, 1 << 20][usize::try_from(dx).ok()?];
    (dz == 0).then(|| (0..len).map(|index| (index % 251) as u8).collect())
}

impl StageHost for Hill {
    fn blocks(&self, out: &mut Vec<u8>) {
        out.clear();
        out.extend((0..32_768_u16).flat_map(u16::to_le_bytes));
    }

    fn ground(&self, x: i64, z: i64) -> Option<Ground> {
        (z >= 0).then(|| Ground {
            height: x,
            biome: (x % 2 == 0).then_some(crate::BiomeId::new(7)),
            water: (x < 0).then_some(0),
            surface: BlockId::new(3),
        })
    }

    fn chunk_ground(&self, cx: i64, cz: i64) -> Option<ChunkGround> {
        self.ground(32 * cx, 32 * cz)?;
        Some(ChunkGround::new(|x, z| {
            self.ground(32 * cx + i64::from(x), 32 * cz + i64::from(z))
                .expect("the whole chunk column is past 0")
        }))
    }

    fn map(&self, dx: i32, dz: i32, from: u32) -> Option<MapPart> {
        Some(MapPart::new(&region(dx, dz)?, from))
    }
}

impl MapHost for Hill {
    fn grounds(&self, grid: &Grid) -> Option<Vec<Ground>> {
        grid.positions().map(|[x, z]| self.ground(x, z)).collect()
    }
}

impl ShapeHost for Hill {
    fn given(&self) -> ChunkGround {
        self.chunk_ground(0, 0).expect("past 0")
    }

    fn map(&self, dx: i32, dz: i32, from: u32) -> Option<MapPart> {
        StageHost::map(self, dx, dz, from)
    }
}

const WORK: [StageWork<'static>; 3] = [
    StageWork::Chunk(&Hill),
    StageWork::Region(&Hill),
    StageWork::Column(&Hill),
];

/// The module's side of [`Hill`], which is at `work`, and the operations it asked
/// for so far.
fn remote(
    work: StageWork<'_>,
    asked: &RefCell<Vec<StageOp>>,
) -> Remote<impl FnMut(StageOp, &[u8], &mut Vec<u8>)> {
    Remote::new(move |op: StageOp, request: &[u8], reply: &mut Vec<u8>| {
        asked.borrow_mut().push(op);
        dispatch_stage(op, request, work, reply).expect("the request decodes");
        assert!(reply.len() <= op.max_reply(), "{op:?}: {}", reply.len());
    })
}

/// What a stage that uses every operation is told, and what it makes.
fn run_stage(host: &dyn StageHost, uniform: Option<BlockId>) -> (Vec<String>, crate::StageReply) {
    let local = |x, y, z| LocalPos::new(x, y, z).unwrap();
    let position = ChunkPos::new(-1, 2, 3).unwrap();
    let mut chunk = StageChunk::new(host, position, 11, uniform);
    let mut answers = vec![
        format!("{:?}", (chunk.position(), chunk.seed(), chunk.uniform())),
        format!("{:?}", chunk.get(local(1, 2, 3))),
    ];
    chunk.set(local(1, 2, 3), BlockId::new(600));
    answers.push(format!("{:?}", chunk.get(local(1, 2, 3))));
    for (x, z) in [(0, 0), (-3, 5), (i64::MIN, i64::MAX), (4, -1)] {
        answers.push(format!("{:?}", chunk.ground(x, z)));
    }
    for (cx, cz) in [(-1, 0), (5, 1), (0, -1)] {
        let ground = chunk.chunk_ground(cx, cz);
        answers.push(format!(
            "{:?}",
            ground.map(|g| [g.at(0, 0), g.at(31, 0), g.at(3, 31)])
        ));
    }
    (answers, chunk.into_reply())
}

#[test]
fn a_stage_over_the_bytes_matches_the_linked_one() {
    for uniform in [None, Some(BlockId::new(5))] {
        let asked = RefCell::default();
        let (answers, reply) = run_stage(&remote(StageWork::Chunk(&Hill), &asked), uniform);
        let linked = run_stage(&Hill, uniform);
        assert_eq!(answers, linked.0);
        assert!(across(&reply) == linked.1, "{uniform:?}");
        // Block (1, 2, 3) is the 1 + 32 * (3 + 32 * 2) = 2145th.
        let found = uniform.map_or(2145, BlockId::index);
        assert_eq!(answers[1], format!("BlockId({found})"));
        assert!(answers.iter().any(|a| a == "None"));
    }
}

#[test]
fn a_region_crosses_in_as_many_pieces_as_it_needs() {
    let asked = RefCell::default();
    let chunk_host = remote(StageWork::Chunk(&Hill), &asked);
    let column_host = remote(StageWork::Column(&Hill), &asked);
    let chunk = StageChunk::new(&chunk_host, ChunkPos::new(0, 0, 0).unwrap(), 0, None);
    let column = ShapeColumn::new(&column_host, [0, 0]);
    // 0, 1, 65 536, 65 537 and 2^20 bytes, and none at all.
    for ((dx, dz), calls) in [(0, 0), (1, 0), (2, 0), (3, 0), (4, 0), (-1, 0), (1, 1)]
        .into_iter()
        .zip([1, 1, 1, 2, 16, 1, 1])
    {
        for given in [chunk.map(dx, dz), column.map(dx, dz)] {
            assert!(given == region(dx, dz), "({dx}, {dz})");
        }
        assert_eq!(asked.take(), vec![StageOp::Map; 2 * calls], "({dx}, {dz})");
    }
}

#[test]
fn a_map_planned_over_the_bytes_sees_the_same_land() {
    let asked = RefCell::default();
    let remote = remote(StageWork::Region(&Hill), &asked);
    let [hosted, linked] =
        [&remote as &dyn MapHost, &Hill].map(|host| MapRegion::new(host, [-2, 3], 16));
    assert_eq!(hosted.ground(-5, 7), Hill.ground(-5, 7));
    assert_eq!(hosted.ground(-5, -1), None);
    asked.take();
    for (columns, rows, calls) in [(64, 64, 1), (64, 65, 2), (5000, 1, 2), (0, 9, 0)] {
        let [x, z] = linked.origin();
        let grid = Grid {
            x,
            z,
            step: 8,
            columns,
            rows,
        };
        let grounds = hosted.grounds(&grid).expect("all past 0");
        assert_eq!(grounds.len() as u32, columns * rows);
        assert!(Some(grounds) == linked.grounds(&grid));
        assert_eq!(asked.take(), vec![StageOp::Land; calls]);
    }
}

#[test]
fn a_column_shaped_over_the_bytes_matches_the_linked_one() {
    let shape = |host: &dyn ShapeHost| {
        let mut column = ShapeColumn::new(host, [3, -4]);
        let given = [(0, 0), (31, 0), (4, 31)].map(|(x, z)| column.given(x, z));
        // Beyond an `i32` at both ends, and a number whose low bits are small.
        for (x, height) in (0..).zip([i64::MIN, -(1 << 32), -7, 1 << 32, i64::MAX]) {
            column.set(x, 2, height, None);
            column.set(x, 3, given[1].height + height / 2, Some(BlockId::new(600)));
        }
        (given, column.into_reply())
    };
    let asked = RefCell::default();
    let (given, reply) = shape(&remote(StageWork::Column(&Hill), &asked));
    let linked = shape(&Hill);
    assert_eq!(given, linked.0);
    assert_eq!(given[1], Hill.ground(31, 0).unwrap());
    assert_eq!(asked.take(), [StageOp::Given], "once, for all its columns");
    let reply = across(&reply);
    assert!(reply == linked.1);
    let heights: Vec<i32> = reply.set().take(5).map(|(_, height, _)| height).collect();
    assert_eq!(heights, [i32::MIN, i32::MIN, -7, i32::MAX, i32::MAX]);
}

#[test]
fn each_import_of_a_stage_is_answered_for_the_work_it_is_of() {
    let mut reply = Vec::new();
    for op in StageOp::ALL {
        let answered = WORK.map(|work| {
            reply.push(9);
            let refused = dispatch_stage(op, &request(op), work, &mut reply).err();
            assert_eq!(reply.is_empty(), refused.is_some());
            assert!(refused.is_none_or(|error| error == StageOpError::Away(op)));
            refused.is_none()
        });
        let expected = match op {
            StageOp::Blocks | StageOp::Ground | StageOp::ChunkGround => [true, false, false],
            StageOp::Map => [true, false, true],
            StageOp::Land => [false, true, false],
            StageOp::Given => [false, false, true],
        };
        assert_eq!(answered, expected, "{op:?}");
    }
}

/// The arguments of `op` that [`Hill`] has the longest answer to.
fn request(op: StageOp) -> Vec<u8> {
    let mut request = Vec::new();
    match op {
        StageOp::Blocks | StageOp::Given => {}
        // A column with a biome and water.
        StageOp::Ground | StageOp::ChunkGround => (-2_i64, 0_i64).encode(&mut request),
        StageOp::Map => ((4, 0), 0_u32).encode(&mut request),
        StageOp::Land => grid(4096, 1).encode(&mut request),
    }
    request
}

fn grid(columns: u32, rows: u32) -> Grid {
    Grid {
        x: 0,
        z: 0,
        step: 1,
        columns,
        rows,
    }
}

#[test]
fn a_stage_s_request_that_is_not_its_arguments_is_refused() {
    let mut reply = vec![9];
    let mut refuse = |op, request: &[u8]| {
        for work in WORK {
            let refused = dispatch_stage(op, request, work, &mut reply);
            assert!(refused.is_err(), "{op:?} {request:?}");
            assert!(reply.is_empty());
        }
    };
    for op in StageOp::ALL {
        refuse(op, &[0x7F]);
        refuse(op, &[0xFF; 200]);
    }
    // A grid too large, also where the product does not fit in 32 bits.
    for (columns, rows) in [(4097, 1), (1, 4097), (65, 64), (1 << 16, 1 << 16)] {
        let mut request = Vec::new();
        grid(columns, rows).encode(&mut request);
        refuse(StageOp::Land, &request);
        let refused = dispatch_stage(StageOp::Land, &request, WORK[1], &mut Vec::new());
        assert_eq!(refused, Err(StageOpError::Request(WireError::BadValue)));
    }
}

#[test]
fn the_imports_of_a_stage_have_these_names_and_largest_replies() {
    let names = StageOp::ALL.map(StageOp::name);
    assert_eq!(
        names,
        [
            "stage_blocks",
            "stage_ground",
            "stage_chunk_ground",
            "stage_map",
            "stage_land",
            "stage_given"
        ]
    );
    assert!(
        Op::ALL.iter().all(|op| !names.contains(&op.name())),
        "the imports are one list"
    );
    let largest = StageOp::ALL.map(|op| {
        let mut reply = Vec::new();
        let answered = WORK
            .map(|work| dispatch_stage(op, &request(op), work, &mut reply).map(|()| reply.len()));
        answered
            .into_iter()
            .find_map(Result::ok)
            .expect("one has it")
    });
    assert_eq!(largest, StageOp::ALL.map(StageOp::max_reply));
}
