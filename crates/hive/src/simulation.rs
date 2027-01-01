//! A game together with its tick counter, its world and, once it has failed,
//! why it is paused.

mod reload;

use std::cell::OnceCell;
use std::fmt;
use std::time::Duration;

use hive_api::{Declarations, KnownNames};
use hive_jobs::Jobs;
use hive_persistence::{Save, SaveFile};
use hive_world::RegistryBuilder;

pub(crate) use self::reload::Reload;
pub use self::reload::ReloadError;
use crate::convert;
use crate::program::Home;
use crate::stages::{self, StageCode};
use crate::{
    ActionDef, Frame, GameFault, OpenError, ParamDef, PresentInput, Program, SoundDef, SoundPlay,
    TextureDef, Tick, TickInput, TickRate, WorldState,
};

/// A game ([`Program`]: a linked [`Game`](crate::Game) or a hosted one) after
/// `init`, with the [`WorldState`] its blocks live in, advancing one tick at a
/// time.
///
/// It knows nothing about time: whoever owns the loop decides when to call
/// [`step`](Self::step) and with which input.
///
/// A game that fails ([`fault`](Self::fault)) is not called again.
pub struct Simulation<P: Program> {
    game: P,
    tick: Tick,
    actions: Vec<ActionDef>,
    params: Vec<ParamDef>,
    textures: Vec<TextureDef>,
    sounds: Vec<SoundDef>,
    world: Home,
    /// The pool that generates the world's terrain.
    jobs: Jobs,
    /// Why the game is paused: the first fault. A cell, since `present` takes
    /// `&self`.
    fault: OnceCell<GameFault>,
    /// The last state of a hosted game, which a reload continues from after a
    /// fault (ADR 0036).
    state: Vec<u8>,
    /// Where the next one is written, so that a failed take keeps the last.
    next_state: Vec<u8>,
    /// The ticks since `state` was taken.
    ticks_since_state: u32,
    /// What `init` was run with, and a second of ticks.
    rate: TickRate,
}

impl<P: Program + fmt::Debug> fmt::Debug for Simulation<P> {
    // Not the pool, which has nothing to show.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Simulation")
            .field("game", &self.game)
            .field("tick", &self.tick)
            .field("actions", &self.actions)
            .field("params", &self.params)
            .field("textures", &self.textures)
            .field("sounds", &self.sounds)
            .field("world", &*self.world)
            .field("fault", &self.fault.get())
            .finish_non_exhaustive()
    }
}

impl<P: Program> Simulation<P> {
    /// Runs [`Game::init`](crate::Game::init) with a [`Setup`](crate::Setup)
    /// for `rate`, keeps the actions, parameters, textures and sounds it
    /// declared, and makes the empty [`WorldState`] of the blocks, biomes and
    /// stages it declared (ADR 0013, 0049, 0056). A hosted game's state is taken
    /// too (ADR 0036).
    ///
    /// # Errors
    ///
    /// The error `init` returned; for a hosted game, the [`GameFault`] that
    /// kept it from starting.
    pub fn new(game: P, rate: TickRate) -> Result<Self, P::StartError> {
        Self::with_jobs(game, rate, stages::game_jobs())
    }

    /// [`new`](Self::new) with the pool given, for a world whose jobs run only
    /// when asked ([`Jobs::inline`]).
    pub(crate) fn with_jobs(
        mut game: P,
        rate: TickRate,
        jobs: Jobs,
    ) -> Result<Self, P::StartError> {
        let known = KnownNames::default();
        let declared = game.start(rate, &known)?;
        let stages = game.stage_code(&declared)?;
        let blocks = convert::registry(&known, &declared.textures, &declared.blocks)?;
        let mut simulation = Self::declared(game, rate, declared, stages, blocks, jobs);
        simulation.game.start_state(&mut simulation.state)?;
        Ok(simulation)
    }

    /// [`with_jobs`](Self::with_jobs) over a save: its block names that the
    /// game did not declare are added to the registry (ADR 0030), the game
    /// takes its state back if `has_state` (the save had a `world.hive`), and
    /// the chunks of a world that never streamed go into the world.
    ///
    /// # Errors
    ///
    /// See [`OpenError`].
    pub(crate) fn open(
        mut game: P,
        rate: TickRate,
        jobs: Jobs,
        save: Save,
        has_state: bool,
    ) -> Result<Self, OpenError> {
        let known = KnownNames::default();
        let declared = game.start(rate, &known).map_err(Into::<OpenError>::into)?;
        let stages = game
            .stage_code(&declared)
            .map_err(Into::<OpenError>::into)?;
        let mut blocks = convert::registry(&known, &declared.textures, &declared.blocks)
            .map_err(OpenError::Setup)?;
        convert::add_saved_blocks(&mut blocks, save.block_names()).map_err(OpenError::Save)?;
        let mut simulation = Self::declared(game, rate, declared, stages, blocks, jobs);
        if has_state {
            simulation
                .game
                .give_state(save.state().0)
                .map_err(Into::<OpenError>::into)?
                .map_err(OpenError::Game)?;
        }
        simulation
            .game
            .start_state(&mut simulation.state)
            .map_err(Into::<OpenError>::into)?;
        simulation.world.open_save(save);
        Ok(simulation)
    }

    /// The simulation of a game whose `init` declared `declared`, with the
    /// registry of its blocks and the code of its stages, if it declared any.
    fn declared(
        game: P,
        rate: TickRate,
        declared: Declarations,
        stages: Option<StageCode>,
        blocks: RegistryBuilder,
        jobs: Jobs,
    ) -> Self {
        let mut world = WorldState::new(blocks.build(), &jobs)
            .with_sounds(declared.sounds.len())
            .with_biomes(&declared.biomes, &declared.trees);
        if let Some(code) = stages {
            world = world.with_stages(declared.stages, code, &jobs);
        }
        Self {
            game,
            tick: Tick(0),
            actions: declared.actions,
            params: declared.params,
            textures: declared.textures,
            world: Home::new(world),
            sounds: declared.sounds,
            jobs,
            fault: OnceCell::new(),
            state: Vec::new(),
            next_state: Vec::new(),
            ticks_since_state: 0,
            rate,
        }
    }

    /// Takes the game's state and the edits into the world's save, with
    /// `params`, and returns the files that changed; see
    /// [`Runner::save`](crate::Runner::save). No file while the game is paused
    /// by a fault, the one of taking the state included.
    pub(crate) fn save(&mut self, params: Vec<(String, f32)>) -> Vec<SaveFile> {
        if self.fault().is_some() {
            return Vec::new();
        }
        let mut state = Vec::new();
        if let Err(fault) = self.game.save_state(&mut state) {
            self.pause(fault);
            return Vec::new();
        }
        self.world.save_changes(state, params)
    }

    /// Runs one tick with `input` and the world, then advances
    /// [`tick`](Self::tick). Around the game's tick, for a world that streams
    /// ([`World::stream`](crate::World::stream)): before it, the chunks whose
    /// jobs are done come into the world; after it, far ones leave and jobs are
    /// submitted. The world remembers the boxes moved
    /// ([`World::move_box`](crate::World::move_box)) from this tick alone, and
    /// every setting goes back to its default before the game's tick, so the
    /// values asked for ([`WorldState::setting`]) are this tick's (ADR 0038).
    ///
    /// `input` is handed to the game as it is: unlike
    /// [`Runner::step`](crate::Runner::step), which takes it from its
    /// collector, nothing here decides what it carries. `input.tick` is not
    /// checked: the caller numbers its inputs with [`tick`](Self::tick).
    ///
    /// A stage of the game's may have failed on one of those chunks (ADR 0056):
    /// the game is then paused before its tick, which does not run or count.
    ///
    /// A hosted game may fail in this tick: it counts, the world keeps what it
    /// had written, and this does nothing from then on
    /// ([`fault`](Self::fault)). Every second of ticks, a hosted game's state
    /// is taken after the tick (ADR 0036).
    pub fn step(&mut self, input: &TickInput) {
        if self.fault().is_some() {
            return;
        }
        self.world.receive_chunks();
        self.pause_if_a_stage_failed();
        if self.fault().is_some() {
            return;
        }
        self.world.clear_moves();
        self.world.reset_settings();
        let result = self.game.run_tick(input, &mut self.world);
        self.world.update_stream();
        self.tick = Tick(self.tick.0 + 1);
        match result {
            Ok(()) => self.keep_state_every_second(),
            Err(fault) => self.pause(fault),
        }
    }

    /// Takes the state if a second of ticks has passed since it was.
    fn keep_state_every_second(&mut self) {
        self.ticks_since_state += 1;
        if self.ticks_since_state < self.rate.hz() {
            return;
        }
        self.ticks_since_state = 0;
        self.take_state();
    }

    /// Takes the state of a hosted game into `state`, which keeps the last one
    /// if the game fails.
    fn take_state(&mut self) {
        self.next_state.clear();
        match self.game.keep_state(&mut self.next_state) {
            Ok(()) => std::mem::swap(&mut self.state, &mut self.next_state),
            Err(fault) => self.pause(fault),
        }
    }

    /// Pauses the game for `fault`, unless it is paused already.
    fn pause(&self, fault: GameFault) {
        // The first fault is the one that says what happened.
        let _ = self.fault.set(fault);
    }

    /// Pauses the game if one of its stages failed on a chunk taken since the
    /// last call. Called right after results are taken, whoever takes them.
    fn pause_if_a_stage_failed(&self) {
        if let Some(error) = self.world.stage_error() {
            self.pause(GameFault::Stage {
                stage: error.stage.clone(),
                why: error.why.clone(),
            });
        }
    }

    /// Why the game is paused: what a hosted game failed with, or a stage of
    /// generation of any game. `None` while it runs.
    pub fn fault(&self) -> Option<&GameFault> {
        self.fault.get()
    }

    /// The last state taken of a hosted game, which a reload continues from.
    #[cfg(test)]
    pub(crate) fn last_state(&self) -> &[u8] {
        &self.state
    }

    /// The pool, which the client also meshes on.
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn jobs(&self) -> &Jobs {
        &self.jobs
    }

    /// Runs queued jobs until `budget` is spent; see [`Jobs::run_pending`].
    pub(crate) fn run_jobs(&mut self, budget: Duration) {
        self.jobs.run_pending(budget);
    }

    /// Loads everything the stream still wants, waiting for the jobs, unless a
    /// stage fails: the game is then paused.
    pub(crate) fn finish_loading(&mut self) {
        self.world.finish_loading();
        self.pause_if_a_stage_failed();
    }

    /// Completes the orders of chunks that are not loaded, waiting for the
    /// jobs, unless a stage fails: the game is then paused.
    pub(crate) fn finish_orders(&mut self) {
        self.world.finish_orders();
        self.pause_if_a_stage_failed();
    }

    /// Asks the game how it looks between its last two ticks; see
    /// [`Game::present`](crate::Game::present). A linked game draws into
    /// `frame` as it is; a hosted one replaces it whole. A paused game, or one
    /// that fails here, leaves it alone.
    pub fn present(&self, input: &PresentInput, frame: &mut Frame) {
        if self.fault().is_some() {
            return;
        }
        if let Err(fault) = self.game.draw(input, frame) {
            self.pause(fault);
        }
    }

    /// The rate of the ticks.
    #[cfg(feature = "client")]
    pub(crate) fn rate(&self) -> TickRate {
        self.rate
    }

    /// The number of ticks run so far, which is the number of the next one.
    pub fn tick(&self) -> Tick {
        self.tick
    }

    /// The actions the game declared, in the order of their [`ActionId`]s.
    ///
    /// [`ActionId`]: crate::ActionId
    pub fn actions(&self) -> &[ActionDef] {
        &self.actions
    }

    /// The parameters the game declared, in the order of their [`ParamId`]s.
    ///
    /// [`ParamId`]: crate::ParamId
    pub fn params(&self) -> &[ParamDef] {
        &self.params
    }

    /// The textures the game declared, in the order of their [`TextureId`]s,
    /// with their pictures as declared: not decoded, and not checked. After a
    /// reload, one no longer declared stays as it was last declared (ADR
    /// 0036).
    ///
    /// [`TextureId`]: crate::TextureId
    pub fn textures(&self) -> &[TextureDef] {
        &self.textures
    }

    /// The sounds the game declared, in the order of their [`SoundId`]s, with
    /// their files as declared: not decoded, and not checked.
    ///
    /// [`SoundId`]: crate::SoundId
    pub fn sounds(&self) -> &[SoundDef] {
        &self.sounds
    }

    /// Moves the sounds the game asked for to the end of `out`; see
    /// [`Runner::take_sounds`](crate::Runner::take_sounds).
    pub(crate) fn take_sounds(&mut self, out: &mut Vec<SoundPlay>) {
        self.world.take_sounds(out);
    }

    /// The world, read-only: what the game wrote in its ticks so far.
    pub fn world(&self) -> &WorldState {
        &self.world
    }

    /// The game, read-only; for tests and tools, not for presentation.
    pub fn game(&self) -> &P {
        &self.game
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::Vec3;
    use crate::{
        ActionId, BlockDef, BlockId, BoxMove, Button, Game, Setup, SetupError, World, WorldPos,
    };

    #[derive(Debug, Default)]
    struct Recorder {
        jump: Option<ActionId>,
        seen: Vec<(Tick, bool)>,
    }

    impl Game for Recorder {
        fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
            self.jump = Some(setup.action("test:jump", Button::Space)?);
            Ok(())
        }

        fn tick(&mut self, input: &TickInput, _: &mut World) {
            let jump = self.jump.expect("init ran");
            self.seen.push((input.tick, input.pressed(jump)));
        }

        fn present(&self, input: &PresentInput, frame: &mut Frame) {
            frame.clear_color.r = input.alpha;
        }
    }

    #[derive(Debug)]
    struct Broken;

    impl Game for Broken {
        fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
            setup.action("nonsense", Button::A).map(|_| ())
        }
        fn tick(&mut self, _: &TickInput, _: &mut World) {}
        fn present(&self, _: &PresentInput, _: &mut Frame) {}
    }

    #[test]
    fn new_runs_init_and_keeps_the_actions() {
        let sim = Simulation::new(Recorder::default(), TickRate::DEFAULT).unwrap();
        assert_eq!(sim.tick(), Tick(0));
        assert_eq!(sim.actions().len(), 1);
        assert_eq!(sim.actions()[0].name, "test:jump");
        assert_eq!(sim.actions()[0].default, Button::Space);
    }

    #[test]
    fn new_keeps_the_params() {
        #[derive(Debug)]
        struct WithParam;
        impl Game for WithParam {
            fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
                setup.param("test:speed", 0.0..=2.0, 1.0).map(|_| ())
            }
            fn tick(&mut self, _: &TickInput, _: &mut World) {}
            fn present(&self, _: &PresentInput, _: &mut Frame) {}
        }
        let sim = Simulation::new(WithParam, TickRate::DEFAULT).unwrap();
        assert_eq!(sim.params().len(), 1);
        assert_eq!(sim.params()[0].name, "test:speed");
        assert_eq!(sim.params()[0].default.to_bits(), 1.0_f32.to_bits());
        assert!(sim.actions().is_empty());
    }

    #[test]
    fn new_returns_the_error_of_init() {
        let err = Simulation::new(Broken, TickRate::DEFAULT).unwrap_err();
        assert_eq!(err, SetupError::InvalidName("nonsense".to_owned()));
    }

    #[test]
    fn step_hands_the_game_the_input_and_advances_the_tick() {
        let mut sim = Simulation::new(Recorder::default(), TickRate::DEFAULT).unwrap();
        let jump = sim.game().jump.unwrap();

        let mut first = TickInput::default();
        first.pressed.insert(jump);
        sim.step(&first);
        assert_eq!(sim.tick(), Tick(1));

        let second = TickInput {
            tick: Tick(1),
            ..TickInput::default()
        };
        sim.step(&second);
        assert_eq!(sim.tick(), Tick(2));
        assert_eq!(sim.game().seen, [(Tick(0), true), (Tick(1), false)]);
    }

    /// Lays a block in its first tick and drops a box on it, moves one box in
    /// the second and none afterwards.
    #[derive(Debug, Default)]
    struct Mover {
        stone: Option<BlockId>,
    }

    impl Game for Mover {
        fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
            self.stone = Some(setup.block(&BlockDef::new("test:stone"))?);
            Ok(())
        }

        fn tick(&mut self, input: &TickInput, world: &mut World) {
            let body = |height, motion| BoxMove {
                position: Vec3::new(0.5, height, 0.5),
                size: Vec3::ONE,
                motion,
            };
            match input.tick {
                Tick(0) => {
                    world
                        .set_block(WorldPos::new(0, 0, 0), self.stone.expect("init ran"))
                        .unwrap();
                    world.move_box(&body(3.0, Vec3::Y * -5.0));
                    world.move_box(&body(8.0, Vec3::X));
                }
                Tick(1) => {
                    world.move_box(&body(5.0, Vec3::Z));
                }
                _ => {}
            }
        }

        fn present(&self, _: &PresentInput, _: &mut Frame) {}
    }

    #[test]
    fn the_world_remembers_the_moves_of_the_latest_tick_only() {
        let mut sim = Simulation::new(Mover::default(), TickRate::DEFAULT).unwrap();
        let heights =
            |sim: &Simulation<Mover>| sim.world().moves().iter().map(|m| m.from.y).collect();
        let mut step = |tick| {
            sim.step(&TickInput {
                tick: Tick(tick),
                ..TickInput::default()
            });
            let moved: Vec<f32> = heights(&sim);
            (moved, sim.world().contacts().to_vec())
        };
        assert_eq!(
            step(0),
            (vec![3.0, 8.0], vec![hive_world::WorldPos::new(0, 0, 0)])
        );
        assert_eq!(step(1), (vec![5.0], vec![]));
        assert_eq!(step(2), (vec![], vec![]));
    }

    #[test]
    fn present_passes_its_input_to_the_game() {
        let sim = Simulation::new(Recorder::default(), TickRate::DEFAULT).unwrap();
        let mut frame = Frame::default();
        let input = PresentInput {
            alpha: 0.25,
            ..PresentInput::default()
        };
        sim.present(&input, &mut frame);
        assert_eq!(frame.clear_color.r.to_bits(), 0.25_f32.to_bits());
    }
}
