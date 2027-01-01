//! The window's save: opening it before the first tick, and then writing what
//! changed by itself (ADR 0032).
//!
//! [`open`] takes hold of the save a game names and starts the game over it.
//! [`Saving`] writes every `interval (s)` of the panel's group `save`, which a
//! game may ask for ([`tuning`](super::tuning)), when the
//! loop falls asleep or the window becomes hidden, and when it closes; before
//! those last two it completes the orders still owed to chunks that are not
//! loaded (ADR 0045), which the periodic save leaves to the next one. Between
//! the ticks only: the loop calls it outside them. It reaches the storage
//! through [`Store`], so that the tests can fake it.

use std::sync::Arc;
use std::time::Duration;

use hive_diagnostics::{Settings, SettingsVisitor, Slider, Stopwatch};
use hive_platform::storage::{SaveName, Storage, StorageError};
use hive_platform::time::Instant;
use hive_worldgen::GENERATOR_VERSION;

use super::RunError;
use super::panel::SavePanel;
use crate::{OpenError, Program, Runner, TickRate};

/// The seconds between two saves a panel can pick (ADR 0032).
const INTERVAL_RANGE: std::ops::RangeInclusive<f32> = 1.0..=60.0;

/// The seconds between two saves to begin with: what a crash may lose
/// (ADR 0032).
const INTERVAL: f32 = 5.0;

/// What the panel says of the last save, under its group `save`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveStatus {
    /// The last save was stored, this long ago.
    Saved(Duration),
    /// The game could not be saved, for this reason, and no save has succeeded
    /// since. The panel shows it in red.
    Failed(String),
}

/// The panel's group `save`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct SaveSettings {
    /// Seconds between two saves, from 1 to 60.
    pub(super) interval: f32,
}

impl Default for SaveSettings {
    fn default() -> Self {
        Self { interval: INTERVAL }
    }
}

impl SaveSettings {
    pub(super) const NAME: &'static str = "save";

    /// The time between two saves: the interval held to its range, or the
    /// default for what is not a number.
    fn period(self) -> Duration {
        let seconds = if self.interval.is_nan() {
            INTERVAL
        } else {
            self.interval
                .clamp(*INTERVAL_RANGE.start(), *INTERVAL_RANGE.end())
        };
        Duration::from_secs_f32(seconds)
    }
}

impl Settings for SaveSettings {
    fn name(&self) -> &'static str {
        Self::NAME
    }

    fn visit(&mut self, visitor: &mut dyn SettingsVisitor) {
        visitor.slider(
            &Slider::new("interval (s)", INTERVAL_RANGE, INTERVAL),
            &mut self.interval,
        );
    }
}

/// What [`Saving`] needs of a storage: `hive_platform`'s [`Storage`], whose
/// methods of the same names say what these do.
pub(super) trait Store {
    fn write(&self, files: Vec<(String, Vec<Arc<[u8]>>)>);
    fn poll(&self) -> Option<Result<(), StorageError>>;
    fn finish(self: Box<Self>) -> Vec<Result<(), StorageError>>;
}

impl Store for Storage {
    fn write(&self, files: Vec<(String, Vec<Arc<[u8]>>)>) {
        Storage::write(self, files);
    }

    fn poll(&self) -> Option<Result<(), StorageError>> {
        Storage::poll(self)
    }

    fn finish(self: Box<Self>) -> Vec<Result<(), StorageError>> {
        Storage::finish(*self)
    }
}

/// The save of the game in the window: when to write it, and how that went.
pub(super) struct Saving {
    pub(super) settings: SaveSettings,
    /// `None` when the game runs unsaved, and once the save was closed.
    store: Option<Box<dyn Store>>,
    /// When the game was last saved, or else opened: the interval runs from it.
    since: Instant,
    /// When a write last succeeded.
    stored: Option<Instant>,
    /// Why the game is not saved, until a write succeeds.
    failure: Option<String>,
    /// Neither asleep nor hidden, so that falling into either saves once.
    awake: bool,
    /// The generator version of the edits of the terrain in view, when it is
    /// not this engine's.
    generator: Option<u32>,
}

impl Saving {
    fn new(store: Option<Box<dyn Store>>, failure: Option<String>, now: Instant) -> Self {
        Self {
            settings: SaveSettings::default(),
            store,
            since: now,
            stored: None,
            failure,
            awake: true,
            generator: None,
        }
    }

    /// One frame, after its ticks: takes the results of earlier writes, and
    /// saves if the interval has passed. Returns the time saving took, if it
    /// saved.
    pub(super) fn frame<P: Program>(
        &mut self,
        now: Instant,
        runner: &mut Runner<P>,
    ) -> Option<Duration> {
        self.poll(now);
        let generator = runner.world().other_generator();
        if generator != self.generator {
            self.generator = generator;
            if let Some(version) = generator {
                log::warn!(
                    "this terrain was edited with generator {version}, this is \
                     {GENERATOR_VERSION}: there may be seams"
                );
            }
        }
        if now.saturating_duration_since(self.since) < self.settings.period() {
            return None;
        }
        self.save(now, runner)
    }

    /// Follows the loop falling asleep and the window being hidden, saving once
    /// when the game goes out of sight.
    pub(super) fn activity<P: Program>(
        &mut self,
        asleep: bool,
        hidden: bool,
        now: Instant,
        runner: &mut Runner<P>,
    ) {
        let awake = !asleep && !hidden;
        if self.awake && !awake {
            self.last_save(now, runner);
        }
        self.awake = awake;
    }

    /// Saves a last time and closes the save. Native: waits until it is
    /// written.
    ///
    /// # Errors
    ///
    /// Why the last write failed, so that something of the game is not stored.
    pub(super) fn exit<P: Program>(
        &mut self,
        now: Instant,
        runner: &mut Runner<P>,
    ) -> Result<(), String> {
        // A failure that arrived since the last frame makes this save try again.
        self.poll(now);
        self.last_save(now, runner);
        let Some(store) = self.store.take() else {
            return Ok(());
        };
        // The last result is that of all that had to be stored: a later try
        // carries what an earlier one could not.
        match store.finish().pop() {
            Some(Err(error)) => Err(error.to_string()),
            _ => Ok(()),
        }
    }

    /// What the panel's line says at `now`; `None` before the first write.
    pub(super) fn status(&self, now: Instant) -> Option<SaveStatus> {
        match (&self.failure, self.stored) {
            (Some(reason), _) => Some(SaveStatus::Failed(reason.clone())),
            (None, Some(stored)) => Some(SaveStatus::Saved(now.saturating_duration_since(stored))),
            (None, None) => None,
        }
    }

    /// The group `save` as the panel takes it, with `status` as its line.
    pub(super) fn panel<'a>(
        &'a mut self,
        status: Option<&'a SaveStatus>,
        paused: bool,
    ) -> SavePanel<'a, 'a> {
        SavePanel {
            paused,
            settings: &mut self.settings,
            status,
            generator: self.generator,
        }
    }

    /// A save that may be the last one: completes the owed orders first, which
    /// are not saved, then saves. A game that runs unsaved waits for nothing.
    fn last_save<P: Program>(&mut self, now: Instant, runner: &mut Runner<P>) {
        if self.store.is_some() {
            runner.finish_orders();
        }
        self.save(now, runner);
    }

    /// Writes what changed since the last save, and after a failure asks the
    /// storage to try again even with nothing new.
    fn save<P: Program>(&mut self, now: Instant, runner: &mut Runner<P>) -> Option<Duration> {
        let store = self.store.as_ref()?;
        let stopwatch = Stopwatch::start();
        let files = runner.save();
        if !files.is_empty() || self.failure.is_some() {
            store.write(
                files
                    .into_iter()
                    .map(|file| (file.name, file.parts))
                    .collect(),
            );
        }
        self.since = now;
        Some(stopwatch.elapsed())
    }

    fn poll(&mut self, now: Instant) {
        let Some(store) = &self.store else {
            return;
        };
        while let Some(result) = store.poll() {
            match result {
                Ok(()) => {
                    self.failure = None;
                    self.stored = Some(now);
                }
                Err(error) => {
                    let reason = error.to_string();
                    // Every interval tries again: the same failure is logged
                    // once.
                    if self.failure.as_ref() != Some(&reason) {
                        log::error!("the game was not saved: {reason}");
                    }
                    self.failure = Some(reason);
                }
            }
        }
    }
}

/// Takes hold of the save `name` and starts `game` over it.
///
/// # Errors
///
/// See [`opened`].
pub(super) async fn open<P: Program>(
    game: P,
    rate: TickRate,
    name: SaveName,
) -> Result<(Runner<P>, Saving), RunError> {
    let storage = Storage::open(&name)
        .await
        .map(|(storage, files)| (Box::new(storage) as Box<dyn Store>, files));
    opened(game, rate, storage)
}

/// What a game starts with: a storage and the files read from it.
type Opened = Result<(Box<dyn Store>, Vec<(String, Vec<u8>)>), StorageError>;

/// Starts `game` over the save that `storage` gave, or unsaved when there is
/// nowhere to store one.
///
/// # Errors
///
/// [`RunError::Save`] when the save is held by another, cannot be read or is
/// not one this game can open, [`RunError::Setup`] if `init` fails and
/// [`RunError::Module`] if a hosted game's module does.
/// Nothing is written in either case.
fn opened<P: Program>(
    game: P,
    rate: TickRate,
    storage: Opened,
) -> Result<(Runner<P>, Saving), RunError> {
    let (store, files) = match storage {
        Ok(opened) => opened,
        Err(error @ StorageError::Unavailable(_)) => {
            let reason = error.to_string();
            log::error!("the game runs unsaved: {reason}");
            let runner = Runner::new(game, rate).map_err(RunError::start)?;
            return Ok((runner, Saving::new(None, Some(reason), Instant::now())));
        }
        Err(error) => return Err(RunError::Save(error.to_string())),
    };
    let runner = Runner::open(game, rate, files).map_err(|error| match error {
        OpenError::Setup(error) => RunError::Setup(error),
        OpenError::Fault(fault) => RunError::Module(fault),
        error => RunError::Save(error.to_string()),
    })?;
    Ok((runner, Saving::new(Some(store), None, Instant::now())))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::rc::Rc;

    use hive_persistence::{Save, TerrainRecord};

    use super::super::tuning::Tuning;
    use super::*;
    use crate::Game;
    use crate::Setting;
    use crate::streaming::terrain_record;
    use crate::{
        BlockDef, BlockId, Fill, Frame, Land, Over, PresentInput, RestoreError, Setup, SetupError,
        Shape, StreamArea, TerrainDef, TickInput, World, WorldGenDef, WorldPos,
    };

    /// What the fake storage was asked to do, and what it answers.
    #[derive(Default)]
    struct Desk {
        /// The names of the files of each write.
        writes: Vec<Vec<String>>,
        results: VecDeque<Result<(), StorageError>>,
        /// What `finish` answers; `None` until it is called.
        last: Vec<Result<(), StorageError>>,
        finished: bool,
    }

    struct Fake(Rc<RefCell<Desk>>);

    impl Store for Fake {
        fn write(&self, files: Vec<(String, Vec<Arc<[u8]>>)>) {
            let names = files.into_iter().map(|(name, _)| name).collect();
            self.0.borrow_mut().writes.push(names);
        }

        fn poll(&self) -> Option<Result<(), StorageError>> {
            self.0.borrow_mut().results.pop_front()
        }

        fn finish(self: Box<Self>) -> Vec<Result<(), StorageError>> {
            let mut desk = self.0.borrow_mut();
            desk.finished = true;
            desk.last.clone()
        }
    }

    /// A game whose state is one byte that changes when the test says so.
    #[derive(Default)]
    struct Counter(Rc<RefCell<u8>>);

    impl Game for Counter {
        fn init(&mut self, _: &mut Setup) -> Result<(), SetupError> {
            Ok(())
        }

        fn tick(&mut self, _: &TickInput, _: &mut World) {}

        fn present(&self, _: &PresentInput, _: &mut Frame) {}

        fn save(&self, out: &mut Vec<u8>) {
            out.push(*self.0.borrow());
        }

        fn restore(&mut self, saved: &[u8]) -> Result<(), RestoreError> {
            match saved {
                [value] => {
                    *self.0.borrow_mut() = *value;
                    Ok(())
                }
                _ => Err(RestoreError("not one byte".to_owned())),
            }
        }
    }

    struct Fixture {
        saving: Saving,
        runner: Runner<Counter>,
        desk: Rc<RefCell<Desk>>,
        state: Rc<RefCell<u8>>,
        start: Instant,
    }

    impl Fixture {
        fn new() -> Self {
            let state = Rc::new(RefCell::new(0));
            let desk = Rc::new(RefCell::new(Desk::default()));
            let start = Instant::now();
            Self {
                saving: Saving::new(Some(Box::new(Fake(Rc::clone(&desk)))), None, start),
                runner: Runner::new(Counter(Rc::clone(&state)), TickRate::DEFAULT).unwrap(),
                desk,
                state,
                start,
            }
        }

        fn at(&self, seconds: f32) -> Instant {
            self.start + Duration::from_secs_f32(seconds)
        }

        /// The frame `seconds` after the start; whether it saved.
        fn frame(&mut self, seconds: f32) -> bool {
            let now = self.at(seconds);
            self.saving.frame(now, &mut self.runner).is_some()
        }

        fn activity(&mut self, asleep: bool, hidden: bool) {
            let now = self.start;
            self.saving.activity(asleep, hidden, now, &mut self.runner);
        }

        fn change(&self) {
            *self.state.borrow_mut() += 1;
        }

        fn writes(&self) -> usize {
            self.desk.borrow().writes.len()
        }

        fn answer(&self, result: Result<(), StorageError>) {
            self.desk.borrow_mut().results.push_back(result);
        }
    }

    fn full() -> StorageError {
        StorageError::Failed("the disk is full".to_owned())
    }

    #[test]
    fn a_game_is_saved_each_time_the_interval_passes() {
        let mut f = Fixture::new();
        assert!(!f.frame(4.9));
        assert_eq!(f.writes(), 0);
        assert!(f.frame(5.0));
        assert_eq!(f.desk.borrow().writes, [["world.hive"]]);
        f.change();
        assert!(!f.frame(9.9), "the interval runs from the last save");
        assert!(f.frame(10.0));
        assert_eq!(f.writes(), 2);
        // Nothing new: the game is asked, and nothing is written.
        assert!(f.frame(15.0));
        assert_eq!(f.writes(), 2);
    }

    #[test]
    fn a_changed_interval_applies_at_once() {
        let mut f = Fixture::new();
        f.saving.settings.interval = 30.0;
        assert!(!f.frame(20.0));
        f.saving.settings.interval = 2.0;
        assert!(f.frame(20.0));
        f.saving.settings.interval = 60.0;
        assert!(!f.frame(79.0));
        assert!(f.frame(80.0));
    }

    /// A game that asks for a save every 20 s.
    struct Patient;

    impl Game for Patient {
        fn init(&mut self, _: &mut Setup) -> Result<(), SetupError> {
            Ok(())
        }

        fn tick(&mut self, _: &TickInput, world: &mut World) {
            world.set_setting(Setting::SaveInterval, 20.0).unwrap();
        }

        fn present(&self, _: &PresentInput, _: &mut Frame) {}
    }

    #[test]
    fn the_interval_a_game_asks_for_is_the_one_saved_at() {
        let start = Instant::now();
        let desk = Rc::new(RefCell::new(Desk::default()));
        let mut saving = Saving::new(Some(fake(&desk)), None, start);
        let mut runner = Runner::new(Patient, TickRate::DEFAULT).unwrap();
        runner.step();
        let mut tuning = Tuning::default();
        tuning.follow(runner.world(), 0.0);
        tuning.settle(&mut [&mut saving.settings]);
        let at = |seconds| start + Duration::from_secs(seconds);
        assert!(saving.frame(at(19), &mut runner).is_none());
        assert!(saving.frame(at(20), &mut runner).is_some());
    }

    #[test]
    fn an_interval_out_of_range_is_held_to_it() {
        let period = |interval| SaveSettings { interval }.period();
        assert_eq!(period(0.0), Duration::from_secs(1));
        assert_eq!(period(1e9), Duration::from_mins(1));
        assert_eq!(period(f32::INFINITY), Duration::from_mins(1));
        assert_eq!(period(f32::NAN), Duration::from_secs(5));
        assert_eq!(SaveSettings::default().period(), Duration::from_secs(5));
    }

    #[test]
    fn falling_asleep_and_being_hidden_save_once_each_time() {
        let mut f = Fixture::new();
        f.activity(false, false);
        assert_eq!(f.writes(), 0, "awake");
        f.activity(true, false);
        assert_eq!(f.writes(), 1, "asleep");
        f.change();
        f.activity(true, false);
        f.activity(false, true);
        assert_eq!(f.writes(), 1, "still out of sight");
        f.activity(false, false);
        assert_eq!(f.writes(), 1, "waking saves nothing");
        f.activity(false, true);
        assert_eq!(f.writes(), 2, "hidden");
    }

    #[test]
    fn closing_saves_and_finishes() {
        let mut f = Fixture::new();
        f.desk.borrow_mut().last = vec![Ok(())];
        assert_eq!(f.saving.exit(f.start, &mut f.runner), Ok(()));
        assert_eq!(f.writes(), 1);
        assert!(f.desk.borrow().finished);
        // Closed: nothing more is written.
        f.change();
        assert!(!f.frame(100.0));
        assert_eq!(f.writes(), 1);
    }

    #[test]
    fn closing_fails_only_if_the_last_write_did() {
        let mut f = Fixture::new();
        f.desk.borrow_mut().last = vec![Ok(()), Err(full())];
        let error = f.saving.exit(f.start, &mut f.runner).unwrap_err();
        assert!(error.contains("the disk is full"), "{error}");

        // A try after the failed one stored everything.
        let mut f = Fixture::new();
        f.desk.borrow_mut().last = vec![Err(full()), Ok(())];
        assert_eq!(f.saving.exit(f.start, &mut f.runner), Ok(()));
    }

    #[test]
    fn closing_after_a_failure_tries_again_with_nothing_new() {
        let mut f = Fixture::new();
        f.frame(5.0);
        f.answer(Err(full()));
        assert_eq!(f.saving.exit(f.at(6.0), &mut f.runner), Ok(()));
        assert_eq!(f.writes(), 2);
        assert_eq!(f.desk.borrow().writes[1], Vec::<String>::new());
    }

    #[test]
    fn a_failure_is_shown_tried_again_and_cleared() {
        let mut f = Fixture::new();
        assert_eq!(f.saving.status(f.at(0.0)), None, "nothing saved yet");
        f.frame(5.0);
        f.answer(Ok(()));
        f.frame(6.0);
        assert_eq!(
            f.saving.status(f.at(9.0)),
            Some(SaveStatus::Saved(Duration::from_secs(3)))
        );

        f.change();
        f.frame(10.0);
        f.answer(Err(full()));
        f.frame(11.0);
        let failed = Some(SaveStatus::Failed(full().to_string()));
        assert_eq!(f.saving.status(f.at(11.0)), failed);
        // Nothing new, and yet the storage is asked to try again.
        assert!(f.frame(15.0));
        assert_eq!(f.writes(), 3);
        assert_eq!(f.desk.borrow().writes[2], Vec::<String>::new());
        assert_eq!(f.saving.status(f.at(16.0)), failed, "until one succeeds");

        f.answer(Ok(()));
        f.frame(17.0);
        assert_eq!(
            f.saving.status(f.at(17.0)),
            Some(SaveStatus::Saved(Duration::ZERO))
        );
        f.frame(20.0);
        assert_eq!(f.writes(), 3, "no more tries with nothing new");
    }

    /// A terrain of one block, told apart from another by its seed.
    fn solid(seed: u64, block: BlockId) -> WorldGenDef {
        WorldGenDef {
            seed,
            land: Land::Hills(TerrainDef {
                base_height: 0.0,
                amplitude: 0.0,
                wavelength: 64.0,
                octaves: 1,
                roughness: 0.5,
                soil_depth: 0,
                surface: block,
                soil: block,
                rock: block,
            }),
            stages: Vec::new(),
        }
    }

    /// A game that streams the terrain of the seed the test sets.
    struct Streamed {
        seed: Rc<RefCell<u64>>,
        stone: BlockId,
    }

    impl Game for Streamed {
        fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
            self.stone = setup.block(&BlockDef::new("test:stone"))?;
            Ok(())
        }

        fn tick(&mut self, _: &TickInput, world: &mut World) {
            let area = StreamArea {
                center: WorldPos::new(0, 0, 0),
                radius: 0,
            };
            world
                .stream(&solid(*self.seed.borrow(), self.stone), &area)
                .expect("valid");
        }

        fn present(&self, _: &PresentInput, _: &mut Frame) {}
    }

    /// Streams around the origin, and on its first tick orders a box far out
    /// of reach, which is then owed.
    #[derive(Default)]
    struct Blasting {
        streamed: Option<Streamed>,
        ordered: bool,
    }

    impl Game for Blasting {
        fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
            let mut streamed = Streamed {
                seed: Rc::new(RefCell::new(1)),
                stone: BlockId::AIR,
            };
            streamed.init(setup)?;
            self.streamed = Some(streamed);
            Ok(())
        }

        fn tick(&mut self, input: &TickInput, world: &mut World) {
            let streamed = self.streamed.as_mut().expect("init ran");
            streamed.tick(input, world);
            if !std::mem::replace(&mut self.ordered, true) {
                let at = WorldPos::new(4000, 0, 0);
                let order = Fill {
                    shape: Shape::Ball {
                        center: at,
                        radius: 40,
                    },
                    block: streamed.stone,
                    over: Over::Any,
                };
                world.fill(&order).expect("a valid order");
            }
        }

        fn present(&self, _: &PresentInput, _: &mut Frame) {}
    }

    #[test]
    fn the_window_completes_orders_before_a_last_save_and_not_before_a_periodic_one() {
        for exit in [false, true] {
            let desk = Rc::default();
            let start = Instant::now();
            let mut saving = Saving::new(Some(fake(&desk)), None, start);
            let mut runner = Runner::new(Blasting::default(), TickRate::DEFAULT).unwrap();
            runner.step();
            let owed = runner.world().waiting();
            assert!(owed > 0);

            let later = start + Duration::from_secs(5);
            assert!(saving.frame(later, &mut runner).is_some(), "periodic");
            assert_eq!(runner.world().waiting(), owed);
            assert_eq!(desk.borrow().writes.len(), 1);

            if exit {
                saving.exit(later, &mut runner).unwrap();
            } else {
                saving.activity(false, true, later, &mut runner);
            }
            assert_eq!(runner.world().waiting(), 0, "{exit}");
            // With the edits the orders made.
            assert_eq!(desk.borrow().writes.len(), 2, "{exit}");
        }
    }

    #[test]
    fn the_panel_is_told_of_edits_of_another_generator_in_view() {
        // The files of a save whose terrain of seed 1 was edited by the next
        // generator.
        let seed = Rc::new(RefCell::new(1));
        let game = || Streamed {
            seed: Rc::clone(&seed),
            stone: BlockId::AIR,
        };
        let registered = Runner::new(game(), TickRate::DEFAULT).unwrap();
        let registry = registered.world().inner().registry();
        let stone = registered.simulation().game().stone;
        let mut save = Save::new();
        let old = save.terrain(TerrainRecord {
            generator: GENERATOR_VERSION + 1,
            ..terrain_record(
                &crate::convert::engine_world_gen(registry, None, None, &solid(1, stone)).unwrap(),
                registry,
            )
        });
        save.set_chunk(
            old,
            hive_world::ChunkPos::new(0, 0, 0).unwrap(),
            None,
            registry,
        );
        save.set_state(Vec::new(), Vec::new());
        let files = save
            .take_changes()
            .into_iter()
            .map(|file| (file.name, file.parts.concat()))
            .collect();

        let desk = Rc::default();
        let (mut runner, mut saving) =
            opened(game(), TickRate::DEFAULT, Ok((fake(&desk), files))).unwrap();
        runner.step();
        saving.frame(Instant::now(), &mut runner);
        assert_eq!(
            saving.panel(None, false).generator,
            Some(GENERATOR_VERSION + 1)
        );

        // A terrain with no edits from before is this generator's.
        *seed.borrow_mut() = 2;
        runner.step();
        saving.frame(Instant::now(), &mut runner);
        assert_eq!(saving.panel(None, false).generator, None);
    }

    fn open_with(storage: Opened) -> Result<(Runner<Counter>, Saving), RunError> {
        opened(Counter::default(), TickRate::DEFAULT, storage)
    }

    fn fake(desk: &Rc<RefCell<Desk>>) -> Box<dyn Store> {
        Box::new(Fake(Rc::clone(desk)))
    }

    #[test]
    fn a_save_is_opened_and_the_game_restored_from_it() {
        let mut runner = Runner::new(Counter(Rc::new(RefCell::new(7))), TickRate::DEFAULT).unwrap();
        let saved = runner
            .save()
            .into_iter()
            .map(|file| (file.name, file.parts.concat()))
            .collect();
        let desk = Rc::default();
        let (mut runner, mut saving) = open_with(Ok((fake(&desk), saved))).unwrap();
        assert_eq!(runner.simulation().game().0.borrow().to_owned(), 7);
        // As it was opened: nothing to write.
        saving.exit(Instant::now(), &mut runner).unwrap();
        assert!(desk.borrow().writes.is_empty());
    }

    #[test]
    fn with_nowhere_to_store_the_game_runs_unsaved_and_says_why() {
        let error = StorageError::Unavailable("no IndexedDB".to_owned());
        let (mut runner, mut saving) = open_with(Err(error.clone())).unwrap();
        let failed = Some(SaveStatus::Failed(error.to_string()));
        assert_eq!(saving.status(Instant::now()), failed);
        let later = Instant::now() + Duration::from_mins(2);
        assert_eq!(saving.frame(later, &mut runner), None);
        assert_eq!(saving.exit(later, &mut runner), Ok(()));
        assert_eq!(saving.status(later), failed);
    }

    #[test]
    fn a_module_that_does_not_start_over_its_save_is_not_a_fault_of_the_save() {
        use crate::module_game::tests::game;

        let desk = Rc::new(RefCell::new(Desk::default()));
        for storage in [
            Ok((fake(&desk), Vec::new())),
            Err(StorageError::Unavailable("no disk".to_owned())),
        ] {
            let started = opened(game(&[("panic", "init")]), TickRate::DEFAULT, storage);
            assert!(matches!(started, Err(RunError::Module(_))));
        }
        assert!(desk.borrow().writes.is_empty());
    }

    #[test]
    fn a_save_that_cannot_be_used_stops_the_game_and_writes_nothing() {
        for error in [StorageError::InUse, full()] {
            match open_with(Err(error.clone())) {
                Err(RunError::Save(reason)) => assert_eq!(reason, error.to_string()),
                _ => panic!("{error}: expected RunError::Save"),
            }
        }
        let desk = Rc::default();
        let damaged = vec![("world.hive".to_owned(), b"not a save".to_vec())];
        match open_with(Ok((fake(&desk), damaged))) {
            Err(RunError::Save(reason)) => assert!(reason.contains("world.hive"), "{reason}"),
            _ => panic!("expected RunError::Save"),
        }
        assert!(desk.borrow().writes.is_empty());
        assert!(!desk.borrow().finished);
    }
}
