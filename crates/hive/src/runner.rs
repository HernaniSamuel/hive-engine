//! The loop, without a window: frames in, ticks and a presentable frame out.

use std::fmt;
use std::time::Duration;

use glam::Vec2;
use hive_jobs::Jobs;
use hive_persistence::{Save, SaveError, SaveFile};

use crate::simulation::Reload;
use crate::stages;
use crate::{
    Button, FixedClock, Frame, GameFault, InputCollector, Loudness, Module, ModuleGame, ParamId,
    PresentInput, Program, ReloadError, RestoreError, SetupError, Simulation, SoundPlay, Tick,
    TickRate, WorldState,
};

/// The file of a save that holds the game's state and the parameters, a name
/// of the format (`hive-persistence`): without it there is nothing to restore.
const WORLD_FILE: &str = "world.hive";

/// Why [`Runner::open`] could not open a game over a save. Nothing of the save
/// is changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenError {
    /// The game's `init` failed.
    Setup(SetupError),
    /// The files are not a save this engine can use.
    Save(SaveError),
    /// The game could not take back its state ([`Game::restore`](crate::Game::restore)).
    Game(RestoreError),
    /// A hosted game failed as it started.
    Fault(GameFault),
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Setup(error) => error.fmt(f),
            Self::Save(error) => error.fmt(f),
            Self::Game(error) => write!(f, "the game could not restore its state: {error}"),
            Self::Fault(fault) => write!(f, "the game's module failed: {fault}"),
        }
    }
}

impl std::error::Error for OpenError {}

impl From<SetupError> for OpenError {
    fn from(error: SetupError) -> Self {
        Self::Setup(error)
    }
}

/// Runs a game ([`Program`]: a linked [`Game`](crate::Game) or a hosted
/// [`ModuleGame`](crate::ModuleGame)) frame by frame: the headless half of the
/// main loop.
///
/// It owns the [`Simulation`], the [`FixedClock`] and the [`InputCollector`],
/// and touches no window, GPU or clock: the caller says how much time passed
/// and which buttons moved. A dedicated server and the tests drive it the same
/// way the window does (ADR 0004).
///
/// A game that fails, a hosted one or one whose stage of generation does, is
/// paused ([`fault`](Self::fault), ADR 0036, 0056): no tick runs,
/// [`present`](Self::present) keeps the last picture and [`save`](Self::save)
/// gives no files.
#[derive(Debug)]
pub struct Runner<P: Program> {
    simulation: Simulation<P>,
    clock: FixedClock,
    collector: InputCollector,
}

impl<P: Program> Runner<P> {
    /// Runs the game's `init` and prepares an empty clock and collector.
    ///
    /// # Errors
    ///
    /// The [`SetupError`] `init` returned; for a hosted game, the
    /// [`GameFault`] that kept it from starting.
    pub fn new(game: P, rate: TickRate) -> Result<Self, P::StartError> {
        Self::with_jobs(game, rate, stages::game_jobs())
    }

    /// [`new`](Self::new) with `threads` worker threads for the background jobs,
    /// whatever the machine has. With 0, and with any number on the web, the jobs
    /// run when the caller says ([`run_jobs`](Self::run_jobs)).
    ///
    /// # Errors
    ///
    /// As [`new`](Self::new).
    pub fn with_threads(game: P, rate: TickRate, threads: usize) -> Result<Self, P::StartError> {
        Self::with_jobs(game, rate, Jobs::with_threads(threads))
    }

    /// [`new`](Self::new) with the pool given, as
    /// [`Simulation::with_jobs`] takes it.
    pub(crate) fn with_jobs(game: P, rate: TickRate, jobs: Jobs) -> Result<Self, P::StartError> {
        let simulation = Simulation::with_jobs(game, rate, jobs)?;
        Ok(Self::around(simulation, rate))
    }

    /// [`new`](Self::new) over a save, given as the names and contents of its
    /// files (ADR 0032); with no files it is `new`, with an empty save.
    ///
    /// After `init`, in this order: a block the save names and the game did
    /// not declare is added, after the game's, as solid magenta under its old
    /// name, which a game may then meet in [`World::block`](crate::World::block) and write (ADR
    /// 0030); [`Game::restore`](crate::Game::restore) gets the game's state, if the save has it; the
    /// chunks of a world that never streamed go into the world; and the
    /// parameters still declared take their saved values, clamped to their
    /// ranges, which the game receives on its first tick. The chunks of a
    /// streamed world come back as its stream asks for them.
    ///
    /// # Errors
    ///
    /// See [`OpenError`].
    pub fn open(game: P, rate: TickRate, files: Vec<(String, Vec<u8>)>) -> Result<Self, OpenError> {
        let has_state = files.iter().any(|(name, _)| name == WORLD_FILE);
        let save = Save::open(files).map_err(OpenError::Save)?;
        let params = save.state().1.to_vec();
        let simulation = Simulation::open(game, rate, stages::game_jobs(), save, has_state)?;
        let mut runner = Self::around(simulation, rate);
        runner.collector.restore_params(&params);
        Ok(runner)
    }

    /// The loop of `simulation`, with an empty clock and collector.
    fn around(simulation: Simulation<P>, rate: TickRate) -> Self {
        let collector = InputCollector::new(simulation.actions(), simulation.params());
        Self {
            simulation,
            clock: FixedClock::new(rate),
            collector,
        }
    }

    /// The files of the save that changed since the last call, or since it was
    /// opened: what [`open`](Self::open) reads back, together with the files
    /// given before and not replaced. Call it between ticks; a second call
    /// with nothing changed gives no file, and so does a game paused by a
    /// fault, which keeps what changed for a later call.
    ///
    /// It asks the game for its state ([`Game::save`](crate::Game::save)), takes the parameters'
    /// values and encodes the chunks written since the last call, about 20 µs
    /// each. An order still owed to chunks that are not loaded is not in them
    /// ([`finish_orders`](Self::finish_orders)). Nothing is stored here: the
    /// files are whole, should be written in
    /// the order given, and are the caller's to keep until they are stored.
    ///
    /// # Panics
    ///
    /// If a length of the save format is exceeded, as a game state of 4 GiB.
    pub fn save(&mut self) -> Vec<SaveFile> {
        self.simulation.save(self.collector.named_values())
    }

    /// Forwards a button event to the [`InputCollector`].
    pub fn input_button(&mut self, button: Button, down: bool, repeat: bool) {
        self.collector.button(button, down, repeat);
    }

    /// Forwards the loss of the keyboard focus to the [`InputCollector`].
    pub fn input_focus_lost(&mut self) {
        self.collector.focus_lost();
    }

    /// Forwards mouse motion to the [`InputCollector`]: `x` to the right, `y`
    /// downwards (see [`InputCollector::look`]). The caller decides whether
    /// the motion counts: the window sends it only while it has captured the
    /// cursor (ADR 0009).
    pub fn input_look(&mut self, delta: Vec2) {
        self.collector.look(delta);
    }

    /// Forwards how loud the player's voice is to the [`InputCollector`], which
    /// gives it to the next tick as [`TickInput::voice`] (see
    /// [`InputCollector::voice`]). With no report, ticks repeat the last one,
    /// and the next tick takes the highest report, so one [`Loudness::ZERO`]
    /// does not end a voice still waiting for its tick. When the voice stops
    /// being measured, report zero in every frame for as long as nothing
    /// measures it.
    ///
    /// [`TickInput::voice`]: crate::TickInput::voice
    pub fn input_voice(&mut self, loudness: Loudness) {
        self.collector.voice(loudness);
    }

    /// Sets a parameter, as a tool does: clamped to its range, and delivered
    /// to the game by the next tick (see [`InputCollector::set_param`]).
    ///
    /// # Panics
    ///
    /// If `id` is not one of this game's parameters.
    pub fn input_param(&mut self, id: ParamId, value: f32) {
        self.collector.set_param(id, value);
    }

    /// The current value of a parameter: what the game has seen or will see on
    /// its next tick.
    ///
    /// # Panics
    ///
    /// If `id` is not one of this game's parameters.
    pub fn param_value(&self, id: ParamId) -> f32 {
        self.collector.param_value(id)
    }

    /// Accounts for a frame that took `elapsed`, runs the ticks it owes, and
    /// returns how many that was.
    ///
    /// Each tick takes its input from the collector, so the first tick of the
    /// frame sees the presses and releases since the previous tick and the
    /// following ones only what is held. A frame that owes no tick leaves the
    /// events in the collector for the next frame.
    ///
    /// A paused game ([`fault`](Self::fault)) runs none and its clock stands;
    /// a tick that fails is counted and is the last. One before which a stage of
    /// generation is found to have failed does not run, and is not counted.
    pub fn frame(&mut self, elapsed: Duration) -> u32 {
        if self.fault().is_some() {
            return 0;
        }
        let first = self.tick();
        for _ in 0..self.clock.advance(elapsed) {
            self.step();
        }
        // At most the ticks owed.
        (self.tick().0 - first.0) as u32
    }

    /// Why the game is paused: what a hosted game failed with (ADR 0036), or a
    /// stage of generation of any game (ADR 0056). `None` while it runs.
    pub fn fault(&self) -> Option<&GameFault> {
        self.simulation.fault()
    }

    /// Runs exactly one tick with the input the collector holds, and leaves
    /// the clock alone.
    ///
    /// Unlike [`Simulation::step`], which is handed its input, this takes it
    /// from the collector, as [`frame`](Self::frame) does for each tick it
    /// owes. The clock is not advanced, so [`present`](Self::present) still
    /// gets the `alpha` it had (0 on a fresh clock). It is for callers that
    /// need an exact number of ticks whatever the tick rate, such as a
    /// screenshot: `frame` clamps a frame to 250 ms, which is shorter than a
    /// tick below 4 Hz. It does nothing while the game is paused.
    pub fn step(&mut self) {
        if self.fault().is_some() {
            return;
        }
        let input = self.collector.take(self.simulation.tick());
        self.simulation.step(&input);
    }

    /// The simulation's pool, for the client's own jobs.
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn jobs(&self) -> &Jobs {
        self.simulation.jobs()
    }

    /// Runs background jobs on this thread until `budget` is spent. Only for a
    /// pool without worker threads, as on the web; with threads it does
    /// nothing, as the workers run the jobs. On the web it also sends the Web
    /// Workers the jobs that can leave this thread, and runs the rest
    /// ([`Jobs::run_pending`]).
    pub fn run_jobs(&mut self, budget: Duration) {
        self.simulation.run_jobs(budget);
    }

    /// Loads everything the world's stream still wants
    /// ([`World::stream`](crate::World::stream)), without running a tick: submits, waits for the
    /// jobs and takes their results until none is left. For tests and
    /// screenshots; a world that does not stream has nothing to wait for. A
    /// stage of generation that fails ends it, and pauses the game
    /// ([`fault`](Self::fault)).
    pub fn finish_loading(&mut self) {
        self.simulation.finish_loading();
    }

    /// Completes every order ([`World::fill`](crate::World::fill)) still owed
    /// to chunks that are not loaded, without running a tick: submits their
    /// jobs, waits for them and takes their results until none is owed (ADR
    /// 0045). Other results that come first are taken too; nothing else is
    /// loaded or unloaded. A stage of generation that fails ends it with orders
    /// still owed, and pauses the game ([`fault`](Self::fault)).
    ///
    /// Owed orders are not saved, so call it before the last
    /// [`save`](Self::save): the window does when it closes, is hidden or
    /// falls asleep, and whoever runs a server does the same. It holds the
    /// thread meanwhile, for an order of the largest size some 0.1 s on native
    /// and half a second in a page (estimates of ADR 0045).
    pub fn finish_orders(&mut self) {
        self.simulation.finish_orders();
    }

    /// Appends the sounds the game asked for ([`World::play_sound`](crate::World::play_sound)) since the
    /// last call to `out`, oldest first, and forgets them.
    ///
    /// For whoever plays them or sends them on, and for the tests of games: a
    /// game cannot read them. They stay until taken, through any number of
    /// ticks, up to 256; more are dropped, so call it at least once a frame.
    pub fn take_sounds(&mut self, out: &mut Vec<SoundPlay>) {
        self.simulation.take_sounds(out);
    }

    /// Fills `frame` with how the game looks now: for a linked game, resets it
    /// to the default ([`Frame::reset`], which keeps the allocation of its
    /// cubes) first; then asks the game with a [`PresentInput`]: the clock's
    /// interpolation factor and the mouse motion still pending, which the next
    /// tick will receive (ADR 0009).
    ///
    /// A hosted game replaces `frame` whole. While it is paused, or if it fails
    /// here, `frame` is left as it was: the last picture, for a caller that
    /// keeps one frame.
    pub fn present(&self, frame: &mut Frame) {
        if self.fault().is_some() {
            return;
        }
        P::before_draw(frame);
        let input = PresentInput {
            alpha: self.clock.alpha(),
            look: self.collector.pending_look(),
        };
        self.simulation.present(&input, frame);
    }

    /// The clock's interpolation factor, which [`present`](Self::present)
    /// gives the game: the client draws its collision boxes with it.
    #[cfg(feature = "client")]
    pub(crate) fn alpha(&self) -> f32 {
        self.clock.alpha()
    }

    /// The time of the simulation that the picture shows, in seconds: the
    /// ticks run, and [`alpha`](Self::alpha) of one more, at the tick rate.
    #[cfg(feature = "client")]
    pub(crate) fn time(&self) -> f64 {
        let ticks = self.tick().0 as f64 + f64::from(self.clock.alpha());
        ticks / f64::from(self.simulation.rate().hz())
    }

    /// The textures the game declared, for the client to decode.
    #[cfg(feature = "client")]
    pub(crate) fn textures(&self) -> &[crate::TextureDef] {
        self.simulation.textures()
    }

    /// The sounds the game declared, for the client to decode.
    #[cfg(feature = "client")]
    pub(crate) fn sounds(&self) -> &[crate::SoundDef] {
        self.simulation.sounds()
    }

    /// The number of ticks run so far.
    pub fn tick(&self) -> Tick {
        self.simulation.tick()
    }

    /// The world, read-only: what the game wrote in its ticks so far.
    pub fn world(&self) -> &WorldState {
        self.simulation.world()
    }

    /// The simulation, read-only; for tests and tools.
    pub fn simulation(&self) -> &Simulation<P> {
        &self.simulation
    }
}

impl Runner<ModuleGame> {
    /// Replaces the game's module with `module`, between two ticks (ADR 0036).
    ///
    /// The old module's state is saved, or, if the game is paused by a fault,
    /// the last one taken is used; the new module is started with the same
    /// options, its `init` is told the names the world already has and it gets
    /// that state back. Blocks and textures keep their ids by name, a block no
    /// longer declared turns magenta, the chunks and their edits stay, and no
    /// terrain is generated again unless the game asks for another or this one
    /// has stages of the game's: those the new module declares the same make it
    /// again, but for the edited chunks (ADR 0057). Parameters
    /// keep their values by name, clamped, except one still at its default,
    /// which takes the new one. Held buttons and the sounds asked for and not
    /// taken are forgotten, the number of the tick goes on and a fault is
    /// over.
    ///
    /// # Errors
    ///
    /// [`ReloadError`], with the old module going on as it was. A fault of the
    /// old one while its state is saved pauses it, as any other does.
    pub fn reload(&mut self, module: &Module) -> Result<(), ReloadError> {
        let reload = self.prepare_reload(module)?;
        self.commit_reload(reload);
        Ok(())
    }

    /// The half of [`reload`](Self::reload) that can fail, leaving the game as
    /// it is: whoever draws checks what the [`Reload`] brings between the
    /// halves.
    pub(crate) fn prepare_reload(&mut self, module: &Module) -> Result<Reload, ReloadError> {
        self.simulation.prepare_reload(module)
    }

    /// Makes what [`prepare_reload`](Self::prepare_reload) made the game, with
    /// no tick run since.
    pub(crate) fn commit_reload(&mut self, reload: Reload) {
        self.collector.reload(&reload.actions, &reload.params);
        self.simulation.commit_reload(reload);
    }

    /// Changes the options the next module is given, so that a test makes a
    /// reload declare something else.
    #[cfg(test)]
    pub(crate) fn set_options(&mut self, options: crate::Options) {
        self.simulation.set_options(options);
    }
}

#[cfg(test)]
mod save_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ActionId, BlockDef, BlockId, Game, Look, Setup, SoundDef, SoundId, TickInput, World,
        WorldPos,
    };
    use std::cell::Cell;

    /// Records every input it ticks with, and the look it is presented with
    /// (in a `Cell`, since `present` takes `&self`).
    #[derive(Debug, Default)]
    struct Recorder {
        jump: Option<ActionId>,
        speed: Option<ParamId>,
        inputs: Vec<TickInput>,
        presented_look: Cell<Look>,
    }

    impl Game for Recorder {
        fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
            self.jump = Some(setup.action("test:jump", Button::Space)?);
            self.speed = Some(setup.param("test:speed", 0.0..=10.0, 5.0)?);
            Ok(())
        }

        fn tick(&mut self, input: &TickInput, _: &mut World) {
            self.inputs.push(*input);
        }

        fn present(&self, input: &PresentInput, frame: &mut Frame) {
            // Leaves a mark if the runner did not reset the frame first.
            frame.clear_color.r += 1.0;
            frame.clear_color.g = input.alpha;
            self.presented_look.set(input.look);
        }
    }

    fn runner() -> (Runner<Recorder>, ActionId) {
        let runner = Runner::new(Recorder::default(), TickRate::DEFAULT).unwrap();
        let jump = runner.simulation().game().jump.unwrap();
        (runner, jump)
    }

    const TICK_30: Duration = Duration::from_nanos(33_333_333);

    #[test]
    fn a_frame_of_three_ticks_gives_the_press_to_the_first_and_down_to_all() {
        let (mut runner, jump) = runner();
        runner.input_button(Button::Space, true, false);
        assert_eq!(runner.frame(TICK_30 * 3), 3);

        let inputs = &runner.simulation().game().inputs;
        assert_eq!(inputs.len(), 3);
        assert!(inputs[0].pressed(jump));
        assert!(!inputs[1].pressed(jump) && !inputs[2].pressed(jump));
        assert!(inputs.iter().all(|input| input.down(jump)));
    }

    #[test]
    fn a_press_during_a_frame_of_no_ticks_reaches_the_next_frames_first_tick() {
        let (mut runner, jump) = runner();
        assert_eq!(runner.frame(Duration::from_millis(10)), 0);
        runner.input_button(Button::Space, true, false);
        assert_eq!(runner.frame(Duration::from_millis(10)), 0);
        assert!(runner.simulation().game().inputs.is_empty());

        assert_eq!(runner.frame(Duration::from_millis(20)), 1);
        let inputs = &runner.simulation().game().inputs;
        assert_eq!(inputs.len(), 1);
        assert!(inputs[0].pressed(jump) && inputs[0].down(jump));
    }

    #[test]
    fn a_tap_inside_one_frame_is_not_lost() {
        let (mut runner, jump) = runner();
        runner.input_button(Button::Space, true, false);
        runner.input_button(Button::Space, false, false);
        runner.frame(TICK_30);
        let input = runner.simulation().game().inputs[0];
        assert!(input.pressed(jump) && input.released(jump) && !input.down(jump));
    }

    #[test]
    fn focus_lost_reaches_the_next_tick_as_a_release() {
        let (mut runner, jump) = runner();
        runner.input_button(Button::Space, true, false);
        runner.frame(TICK_30);
        runner.input_focus_lost();
        runner.frame(TICK_30);
        let input = runner.simulation().game().inputs[1];
        assert!(input.released(jump) && !input.down(jump));
    }

    #[test]
    fn tick_numbers_in_the_input_match_the_simulation_tick() {
        let (mut runner, _) = runner();
        runner.frame(TICK_30 * 2);
        runner.frame(Duration::from_millis(5));
        runner.frame(TICK_30);
        assert_eq!(runner.tick(), Tick(3));
        let numbers: Vec<Tick> = runner
            .simulation()
            .game()
            .inputs
            .iter()
            .map(|input| input.tick)
            .collect();
        assert_eq!(numbers, [Tick(0), Tick(1), Tick(2)]);
    }

    #[test]
    fn present_gets_the_pending_look_and_the_next_tick_the_same_motion() {
        let (mut runner, _) = runner();
        runner.frame(TICK_30);
        let present_look = |runner: &Runner<Recorder>| {
            runner.present(&mut Frame::default());
            runner.simulation().game().presented_look.get()
        };
        assert_eq!(present_look(&runner), Look::ZERO);

        runner.input_look(Vec2::new(4.0, -1.0));
        runner.input_look(Vec2::new(2.0, 0.5));
        let sum = Look::new(Vec2::new(6.0, -0.5));
        // Several presents in a row see the same pending motion.
        assert_eq!(present_look(&runner), sum);
        assert_eq!(present_look(&runner), sum);

        // A frame that owes no tick leaves it pending; the one that owes the
        // tick delivers exactly what `present` showed, and nothing is left.
        assert_eq!(runner.frame(Duration::from_millis(10)), 0);
        assert_eq!(present_look(&runner), sum);
        assert_eq!(runner.frame(TICK_30), 1);
        assert_eq!(runner.simulation().game().inputs[1].look, sum);
        assert_eq!(present_look(&runner), Look::ZERO);
    }

    #[test]
    fn look_reaches_only_the_first_tick_of_a_frame() {
        let (mut runner, _) = runner();
        runner.input_look(Vec2::new(1.0, 2.0));
        runner.frame(TICK_30 * 3);
        let inputs = &runner.simulation().game().inputs;
        assert_eq!(inputs[0].look, Look::new(Vec2::new(1.0, 2.0)));
        assert_eq!((inputs[1].look, inputs[2].look), (Look::ZERO, Look::ZERO));
    }

    #[test]
    fn focus_lost_drops_the_pending_look_before_present_and_tick() {
        let (mut runner, _) = runner();
        runner.input_look(Vec2::new(5.0, 5.0));
        runner.input_focus_lost();
        runner.present(&mut Frame::default());
        assert_eq!(runner.simulation().game().presented_look.get(), Look::ZERO);
        runner.frame(TICK_30);
        assert_eq!(runner.simulation().game().inputs[0].look, Look::ZERO);
    }

    #[test]
    fn every_tick_of_a_frame_gets_the_same_voice() {
        let (mut runner, _) = runner();
        runner.input_voice(Loudness::new(0.3));
        assert_eq!(runner.frame(TICK_30 * 3), 3);
        // A frame that owes no tick keeps the report for the next one.
        runner.input_voice(Loudness::new(0.8));
        assert_eq!(runner.frame(Duration::from_millis(10)), 0);
        runner.input_voice(Loudness::ZERO);
        runner.frame(TICK_30);

        let voices: Vec<Loudness> = runner
            .simulation()
            .game()
            .inputs
            .iter()
            .map(|input| input.voice)
            .collect();
        let (first, later) = (Loudness::new(0.3), Loudness::new(0.8));
        assert_eq!(voices, [first, first, first, later]);
    }

    #[test]
    fn present_gets_the_clocks_alpha_and_a_reset_frame() {
        let (mut runner, _) = runner();
        // 20 ms of a 33 333 333 ns tick stays in the accumulator.
        runner.frame(Duration::from_millis(20));
        let mut expected = FixedClock::new(TickRate::DEFAULT);
        expected.advance(Duration::from_millis(20));

        let mut frame = Frame::default();
        // A dirty frame from the previous present must not leak into this one.
        frame.clear_color.r = 5.0;
        frame.camera.fov_y = 1.0;
        frame.cubes.push(crate::Cube {
            center: crate::math::Vec3::ONE,
            size: 1.0,
            color: crate::Color::default(),
        });
        runner.present(&mut frame);
        assert_eq!(frame.camera, crate::Camera::default());
        assert!(frame.cubes.is_empty());
        assert_eq!(frame.clear_color.g.to_bits(), expected.alpha().to_bits());
        assert_eq!(frame.clear_color.r.to_bits(), 1.0_f32.to_bits());
        assert!(frame.clear_color.g > 0.5 && frame.clear_color.g < 0.7);
    }

    fn speed(runner: &Runner<Recorder>) -> ParamId {
        runner.simulation().game().speed.unwrap()
    }

    #[test]
    fn the_first_tick_carries_the_default_and_a_change_reaches_exactly_the_next() {
        let (mut runner, _) = runner();
        let speed = speed(&runner);
        assert_eq!(runner.param_value(speed).to_bits(), 5.0_f32.to_bits());
        runner.frame(TICK_30);
        // A change while no tick is owed waits for the next tick.
        runner.input_param(speed, 8.0);
        assert_eq!(runner.param_value(speed).to_bits(), 8.0_f32.to_bits());
        assert_eq!(runner.frame(Duration::from_millis(10)), 0);
        runner.frame(TICK_30);
        runner.frame(TICK_30);

        let seen: Vec<Option<f32>> = runner
            .simulation()
            .game()
            .inputs
            .iter()
            .map(|input| input.param(speed))
            .collect();
        assert_eq!(seen, [Some(5.0), Some(8.0), None]);
    }

    #[test]
    fn a_change_in_a_frame_of_several_ticks_reaches_only_the_first() {
        let (mut runner, _) = runner();
        let speed = speed(&runner);
        runner.frame(TICK_30);
        runner.input_param(speed, 1.0);
        runner.frame(TICK_30 * 3);
        let inputs = &runner.simulation().game().inputs;
        assert_eq!(inputs[1].param(speed), Some(1.0));
        assert_eq!(
            (inputs[2].param(speed), inputs[3].param(speed)),
            (None, None)
        );
    }

    #[test]
    fn input_param_clamps_and_ignores_nan() {
        let (mut runner, _) = runner();
        let speed = speed(&runner);
        runner.frame(TICK_30);
        runner.input_param(speed, f32::NAN);
        assert_eq!(runner.param_value(speed).to_bits(), 5.0_f32.to_bits());
        runner.input_param(speed, 99.0);
        assert_eq!(runner.param_value(speed).to_bits(), 10.0_f32.to_bits());
        runner.frame(TICK_30);
        assert_eq!(
            runner.simulation().game().inputs[1].param(speed),
            Some(10.0)
        );
    }

    #[test]
    fn step_runs_one_tick_at_any_rate_and_leaves_alpha_at_zero() {
        for hz in [1, 30, 240] {
            let rate = TickRate::new(hz).unwrap();
            let mut runner = Runner::new(Recorder::default(), rate).unwrap();
            runner.input_button(Button::Space, true, false);
            runner.step();
            assert_eq!(runner.tick(), Tick(1), "{hz} Hz");
            let inputs = &runner.simulation().game().inputs;
            assert_eq!(inputs.len(), 1);
            // It takes its input from the collector, like `frame`.
            assert!(inputs[0].pressed(runner.simulation().game().jump.unwrap()));
            assert_eq!(inputs[0].param(speed(&runner)), Some(5.0));

            let mut frame = Frame::default();
            runner.present(&mut frame);
            assert_eq!(frame.clear_color.g.to_bits(), 0.0_f32.to_bits(), "{hz} Hz");

            runner.step();
            assert_eq!(runner.tick(), Tick(2));
            runner.present(&mut frame);
            assert_eq!(frame.clear_color.g.to_bits(), 0.0_f32.to_bits(), "{hz} Hz");
        }
    }

    #[test]
    fn step_does_not_touch_the_accumulated_time() {
        let (mut runner, _) = runner();
        runner.frame(Duration::from_millis(20));
        let mut before = Frame::default();
        runner.present(&mut before);
        runner.step();
        let mut after = Frame::default();
        runner.present(&mut after);
        assert_eq!(
            before.clear_color.g.to_bits(),
            after.clear_color.g.to_bits()
        );
        assert!(after.clear_color.g > 0.5);
    }

    #[test]
    fn new_returns_the_error_of_init() {
        #[derive(Debug)]
        struct Broken;
        impl Game for Broken {
            fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
                setup.action("nonsense", Button::A).map(|_| ())
            }
            fn tick(&mut self, _: &TickInput, _: &mut World) {}
            fn present(&self, _: &PresentInput, _: &mut Frame) {}
        }
        let err = Runner::new(Broken, TickRate::DEFAULT).unwrap_err();
        assert_eq!(err, SetupError::InvalidName("nonsense".to_owned()));
    }

    /// Declares two blocks, writes them in its first tick, and in each later
    /// tick records what it reads back.
    #[derive(Debug, Default)]
    struct Builder {
        stone: Option<BlockId>,
        dirt: Option<BlockId>,
        read_back: Vec<[BlockId; 3]>,
    }

    const STONE_AT: WorldPos = WorldPos::new(-1, 0, 5);
    const DIRT_AT: WorldPos = WorldPos::new(40, 3, -33);
    const EMPTY_AT: WorldPos = WorldPos::new(0, 0, 0);

    impl Game for Builder {
        fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
            self.stone = Some(setup.block(&BlockDef::new("test:stone"))?);
            self.dirt = Some(setup.block(&BlockDef::new("test:dirt"))?);
            Ok(())
        }

        fn tick(&mut self, input: &TickInput, world: &mut World) {
            let (stone, dirt) = (self.stone.unwrap(), self.dirt.unwrap());
            if input.tick == Tick(0) {
                world
                    .set_blocks(&[(STONE_AT, stone), (DIRT_AT, dirt)])
                    .unwrap();
            } else {
                self.read_back
                    .push([STONE_AT, DIRT_AT, EMPTY_AT].map(|pos| world.block(pos)));
            }
        }

        fn present(&self, _: &PresentInput, _: &mut Frame) {}
    }

    #[test]
    fn blocks_a_game_writes_in_a_tick_are_read_back_on_the_next_and_seen_by_the_runner() {
        let mut runner = Runner::new(Builder::default(), TickRate::DEFAULT).unwrap();
        assert_eq!(runner.world().block(STONE_AT), BlockId::AIR);

        runner.step();
        let (stone, dirt) = {
            let game = runner.simulation().game();
            (game.stone.unwrap(), game.dirt.unwrap())
        };
        assert_eq!((stone.index(), dirt.index()), (1, 2));
        assert_eq!(runner.world().block(STONE_AT), stone);
        assert_eq!(runner.world().block(DIRT_AT), dirt);

        runner.step();
        assert_eq!(
            runner.simulation().game().read_back,
            [[stone, dirt, BlockId::AIR]]
        );
        assert_eq!(runner.world().block(EMPTY_AT), BlockId::AIR);
    }

    /// Asks for one sound a tick, at the tick's number along x.
    #[derive(Debug, Default)]
    struct Clicker {
        click: Option<SoundId>,
    }

    impl Game for Clicker {
        fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
            self.click = Some(setup.sound(&SoundDef {
                name: "test:click".to_owned(),
                wav: Vec::new(),
            })?);
            Ok(())
        }

        fn tick(&mut self, input: &TickInput, world: &mut World) {
            world
                .play_sound(&click(self.click.unwrap(), input.tick.0))
                .unwrap();
        }

        fn present(&self, _: &PresentInput, _: &mut Frame) {}
    }

    fn click(sound: SoundId, tick: u64) -> SoundPlay {
        SoundPlay {
            sound,
            position: crate::math::Vec3::new(tick as f32, 0.0, 0.0),
            volume: 1.0,
            pitch: 1.0,
        }
    }

    #[test]
    fn the_sounds_of_several_ticks_are_taken_once_in_order() {
        let mut runner = Runner::new(Clicker::default(), TickRate::DEFAULT).unwrap();
        let sound = runner.simulation().game().click.unwrap();
        assert_eq!(
            runner.simulation().sounds()[sound.index()].name,
            "test:click"
        );

        assert_eq!(runner.frame(TICK_30 * 3), 3);
        runner.step();
        // What `out` holds already stays in front.
        let mut out = vec![click(sound, 99)];
        runner.take_sounds(&mut out);
        assert_eq!(out, [99, 0, 1, 2, 3].map(|tick| click(sound, tick)));

        out.clear();
        runner.take_sounds(&mut out);
        assert_eq!(out, []);
        runner.step();
        runner.take_sounds(&mut out);
        assert_eq!(out, [click(sound, 4)]);
    }
}
