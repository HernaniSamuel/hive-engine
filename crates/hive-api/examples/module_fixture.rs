//! A game built as a module, for the tests and benchmarks of hosting one
//! (`hive`, ADR 0033, 0035). They build it with cargo for
//! `wasm32-unknown-unknown`, and some also link it, from this file.
//!
//! Its options choose what it declares and where it fails:
//!
//! | Name | Text |
//! |---|---|
//! | `blocks` | the names of the blocks, with commas; default `fixture:stone` |
//! | `calls` | the calls to the engine of each tick, default 6 |
//! | `terrain` | any: each tick also streams a flat terrain of the first block |
//! | `panic` | `create`, `init`, `tick`, `present`, `save` or `restore` |
//! | `at` | the number of ticks run before `tick`, `present` and `save` panic |
//! | `refuse` | `init` or `restore`: an error of the game's, not a fault |
//! | `bad_ids` | any: each tick also gives the engine ids it did not declare |
//!
//! The calls of a tick go round writing a block, reading it back, a ray, a box,
//! a sound and a question of whether a chunk is loaded. Tick `n` writes at
//! `(n % 1024, 0, 0)`, so that what each tick did can be seen in the world, and
//! a benchmark of many ticks fills no more than 32 chunks. Its state
//! is the number of ticks it ran and the number of ids refused.

use hive_api::math::Vec3;
use hive_api::{
    ActionId, BlockDef, BlockId, BoxMove, Button, Cube, Frame, Game, Options, PresentInput, Ray,
    RestoreError, Setup, SetupError, SoundDef, SoundId, SoundPlay, StreamArea, TerrainDef,
    TickInput, World, WorldGenDef, WorldPos,
};

/// The fixture game.
#[derive(Debug)]
pub struct Fixture {
    options: Options,
    jump: Option<ActionId>,
    blocks: Vec<BlockId>,
    sound: Option<SoundId>,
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
        setup.param("fixture:speed", 0.0..=4.0, 1.0)?;
        let names = self.options.get("blocks").unwrap_or("fixture:stone");
        for name in names.split(',') {
            self.blocks.push(setup.block(&BlockDef::new(name))?);
        }
        self.sound = Some(setup.sound(&SoundDef {
            name: "fixture:step".to_owned(),
            wav: Vec::new(),
        })?);
        if self.options.get("refuse") == Some("init") {
            setup.action("fixture:jump", Button::Enter)?;
        }
        Ok(())
    }

    fn tick(&mut self, input: &TickInput, world: &mut World) {
        for call in 0..self.calls {
            self.call(call, world);
        }
        if self.options.get("terrain").is_some()
            && let Some(&stone) = self.blocks.first()
        {
            let terrain = TerrainDef {
                base_height: -4.0,
                amplitude: 0.0,
                wavelength: 64.0,
                octaves: 1,
                roughness: 0.5,
                soil_depth: 0,
                surface: stone,
                soil: stone,
                rock: stone,
            };
            let area = StreamArea {
                center: WorldPos::new(0, 0, 0),
                radius: 1,
            };
            let _ = world.stream(&WorldGenDef { seed: 1, terrain }, &area);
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
        frame.cubes.push(Cube {
            center: Vec3::new(self.ticks as f32, self.jumps as f32, self.refused as f32),
            size: 1.0,
            color: frame.clear_color,
        });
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
