//! A game finds a block with [`World::raycast`] in its tick, and breaks and
//! places against what it hit (ADR 0022), through the public API alone.

use hive::math::Vec3;
use hive::{
    BlockDef, BlockId, Frame, Game, PresentInput, Ray, Setup, SetupError, Simulation, TickInput,
    TickRate, World, WorldPos,
};

/// Looks straight down at a floor block: it places one on it, then breaks what
/// it sees.
#[derive(Debug, Default)]
struct Builder {
    stone: Option<BlockId>,
}

const FLOOR: WorldPos = WorldPos::new(0, 0, 0);
const ABOVE: WorldPos = WorldPos::new(0, 1, 0);

/// Down the middle of the column of `FLOOR`, from four blocks up.
const DOWN: Ray = Ray {
    origin: Vec3::new(0.5, 4.5, 0.5),
    direction: Vec3::NEG_Y,
    reach: 8.0,
};

impl Game for Builder {
    fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
        self.stone = Some(setup.block(&BlockDef::new("test:stone"))?);
        Ok(())
    }

    fn tick(&mut self, input: &TickInput, world: &mut World) {
        let stone = self.stone.expect("init ran");
        match input.tick.0 {
            0 => world.set_block(FLOOR, stone).expect("loaded"),
            1 => {
                let at = world.raycast(&DOWN).and_then(|hit| hit.before);
                world
                    .set_block(at.expect("a face was hit"), stone)
                    .expect("loaded");
            }
            _ => {
                let hit = world.raycast(&DOWN).expect("a block");
                world.set_block(hit.block, BlockId::AIR).expect("loaded");
            }
        }
    }

    fn present(&self, _: &PresentInput, _: &mut Frame) {}
}

#[test]
fn a_game_breaks_and_places_through_a_hit() {
    let mut sim = Simulation::new(Builder::default(), TickRate::DEFAULT).expect("init");
    let step = |sim: &mut Simulation<Builder>| {
        let input = TickInput {
            tick: sim.tick(),
            ..TickInput::default()
        };
        sim.step(&input);
    };
    let stone = sim.game().stone.expect("init ran");

    step(&mut sim);
    step(&mut sim);
    assert_eq!(sim.world().block(ABOVE), stone, "placed on the floor");
    assert_eq!(sim.world().block(FLOOR), stone);

    step(&mut sim);
    assert_eq!(sim.world().block(ABOVE), BlockId::AIR, "the top one broke");
    assert_eq!(sim.world().block(FLOOR), stone);
}
