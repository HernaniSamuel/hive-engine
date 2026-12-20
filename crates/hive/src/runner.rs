//! The loop, without a window: frames in, ticks and a presentable frame out.

use std::time::Duration;

use crate::{
    Button, FixedClock, Frame, Game, InputCollector, SetupError, Simulation, Tick, TickRate,
};

/// Runs a [`Game`] frame by frame: the headless half of the main loop.
///
/// It owns the [`Simulation`], the [`FixedClock`] and the [`InputCollector`],
/// and touches no window, GPU or clock: the caller says how much time passed
/// and which buttons moved. A dedicated server and the tests drive it the same
/// way the window does (ADR 0004).
#[derive(Debug)]
pub struct Runner<G: Game> {
    simulation: Simulation<G>,
    clock: FixedClock,
    collector: InputCollector,
}

impl<G: Game> Runner<G> {
    /// Runs the game's `init` and prepares an empty clock and collector.
    ///
    /// # Errors
    ///
    /// The [`SetupError`] `init` returned.
    pub fn new(game: G, rate: TickRate) -> Result<Self, SetupError> {
        let simulation = Simulation::new(game, rate)?;
        let collector = InputCollector::new(simulation.actions());
        Ok(Self {
            simulation,
            clock: FixedClock::new(rate),
            collector,
        })
    }

    /// Forwards a button event to the [`InputCollector`].
    pub fn input_button(&mut self, button: Button, down: bool, repeat: bool) {
        self.collector.button(button, down, repeat);
    }

    /// Forwards the loss of the keyboard focus to the [`InputCollector`].
    pub fn input_focus_lost(&mut self) {
        self.collector.focus_lost();
    }

    /// Accounts for a frame that took `elapsed`, runs the ticks it owes, and
    /// returns how many that was.
    ///
    /// Each tick takes its input from the collector, so the first tick of the
    /// frame sees the presses and releases since the previous tick and the
    /// following ones only what is held. A frame that owes no tick leaves the
    /// events in the collector for the next frame.
    pub fn frame(&mut self, elapsed: Duration) -> u32 {
        let ticks = self.clock.advance(elapsed);
        for _ in 0..ticks {
            let input = self.collector.take(self.simulation.tick());
            self.simulation.step(&input);
        }
        ticks
    }

    /// Fills `frame` with how the game looks now: resets it to the default,
    /// then asks the game with the clock's interpolation factor.
    pub fn present(&self, frame: &mut Frame) {
        *frame = Frame::default();
        self.simulation.present(self.clock.alpha(), frame);
    }

    /// The number of ticks run so far.
    pub fn tick(&self) -> Tick {
        self.simulation.tick()
    }

    /// The simulation, read-only; for tests and tools.
    pub fn simulation(&self) -> &Simulation<G> {
        &self.simulation
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ActionId, Setup, TickInput};

    /// Records every input it ticks with and the alpha it is presented with.
    #[derive(Debug, Default)]
    struct Recorder {
        jump: Option<ActionId>,
        inputs: Vec<TickInput>,
    }

    impl Game for Recorder {
        fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
            self.jump = Some(setup.action("test:jump", Button::Space)?);
            Ok(())
        }

        fn tick(&mut self, input: &TickInput) {
            self.inputs.push(*input);
        }

        fn present(&self, alpha: f32, frame: &mut Frame) {
            // Leaves a mark if the runner did not reset the frame first.
            frame.clear_color.r += 1.0;
            frame.clear_color.g = alpha;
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
    fn present_gets_the_clocks_alpha_and_a_reset_frame() {
        let (mut runner, _) = runner();
        // 20 ms of a 33 333 333 ns tick stays in the accumulator.
        runner.frame(Duration::from_millis(20));
        let mut expected = FixedClock::new(TickRate::DEFAULT);
        expected.advance(Duration::from_millis(20));

        let mut frame = Frame::default();
        // A dirty frame from the previous present must not leak into this one.
        frame.clear_color.r = 5.0;
        runner.present(&mut frame);
        assert_eq!(frame.clear_color.g.to_bits(), expected.alpha().to_bits());
        assert_eq!(frame.clear_color.r.to_bits(), 1.0_f32.to_bits());
        assert!(frame.clear_color.g > 0.5 && frame.clear_color.g < 0.7);
    }

    #[test]
    fn new_returns_the_error_of_init() {
        #[derive(Debug)]
        struct Broken;
        impl Game for Broken {
            fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
                setup.action("nonsense", Button::A).map(|_| ())
            }
            fn tick(&mut self, _: &TickInput) {}
            fn present(&self, _: f32, _: &mut Frame) {}
        }
        let err = Runner::new(Broken, TickRate::DEFAULT).unwrap_err();
        assert_eq!(err, SetupError::InvalidName("nonsense".to_owned()));
    }
}
