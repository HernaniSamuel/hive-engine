use std::sync::Barrier;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use hive_world::ChunkBlocks;

use super::*;
use crate::generator::{Generator, Land, WorldGenDef};
use crate::land::Ground;
use crate::land::tests::{coasts, of_hills};
use crate::stage::StageContext;

type Map = dyn Fn(&MapContext<'_>) -> Result<Vec<u8>, StageError> + Send + Sync;
type Run = dyn Fn(&StageContext<'_>) -> Result<(), StageError> + Send + Sync;

/// A stage that writes nothing, with a map made by a function.
struct Planner {
    name: &'static str,
    side: Option<u16>,
    map: Box<Map>,
    run: Box<Run>,
    /// The positions of the regions made, in order.
    made: Arc<Mutex<Vec<[i64; 2]>>>,
}

impl Stage for Planner {
    fn name(&self) -> &str {
        self.name
    }

    fn run(&self, context: &StageContext<'_>, _: &mut ChunkBlocks) -> Result<(), StageError> {
        (self.run)(context)
    }

    fn map_side(&self) -> Option<u16> {
        self.side
    }

    fn map(&self, region: &MapContext<'_>) -> Result<Vec<u8>, StageError> {
        self.made.lock().unwrap().push(region.position());
        (self.map)(region)
    }
}

fn planner(
    side: u16,
    map: impl Fn(&MapContext<'_>) -> Result<Vec<u8>, StageError> + Send + Sync + 'static,
    run: impl Fn(&StageContext<'_>) -> Result<(), StageError> + Send + Sync + 'static,
) -> Planner {
    Planner {
        name: "test:planner",
        side: Some(side),
        map: Box::new(map),
        run: Box::new(run),
        made: Arc::default(),
    }
}

/// A region that says which one it is.
#[allow(clippy::unnecessary_wraps)] // It is given as `Stage::map`.
fn named(region: &MapContext<'_>) -> Result<Vec<u8>, StageError> {
    Ok(bytes_of(region.position()))
}

fn bytes_of(position: [i64; 2]) -> Vec<u8> {
    position.into_iter().flat_map(i64::to_le_bytes).collect()
}

fn empty() -> WorldGenDef {
    WorldGenDef {
        seed: 7,
        land: Land::Empty,
    }
}

fn with(def: &WorldGenDef, stage: Planner) -> Generator {
    Generator::with_game_stages(def, vec![Box::new(stage)], Vec::new())
}

fn pos(x: i64, y: i64, z: i64) -> ChunkPos {
    ChunkPos::new(x, y, z).expect("in range")
}

fn generate(generator: &Generator, at: ChunkPos) -> Result<ChunkBlocks, StageError> {
    let mut blocks = ChunkBlocks::new();
    generator.generate(at, &mut blocks).map(|()| blocks)
}

#[test]
fn a_chunk_reads_its_region_and_those_around_it() {
    let side = 16;
    let stage = planner(side, named, move |context| {
        let at = context.position();
        let own = [at.x(), at.z()].map(|c| c.div_euclid(side.into()));
        for (dx, dz) in [(0, 0), (1, 0), (0, -1), (-3, 5)] {
            let region = context.map(dx, dz)?.expect("in the world");
            let expected = bytes_of([own[0] + i64::from(dx), own[1] + i64::from(dz)]);
            assert_eq!(*region, *expected);
            let taken = context.land().map(dx, dz)?.expect("in the world");
            assert!(Arc::ptr_eq(&region, &taken), "the same region, made once");
        }
        Ok(())
    });
    let made = Arc::clone(&stage.made);
    let generator = with(&empty(), stage);
    for at in [
        pos(0, 0, 0),
        pos(15, 9, 15),
        pos(-1, 0, 16),
        pos(-17, -4, -16),
    ] {
        generate(&generator, at).expect("no stage fails");
    }
    let mut regions = made.lock().unwrap().clone();
    // That of the chunk comes first, before the stage runs.
    assert_eq!(regions[0], [0, 0]);
    let count = regions.len();
    regions.sort_unstable();
    regions.dedup();
    assert_eq!(regions.len(), count, "each is made once");
}

#[test]
fn the_region_is_there_for_a_stage_that_does_not_read_it() {
    let stage = planner(4, named, |_| Ok(()));
    let made = Arc::clone(&stage.made);
    // High above the land.
    generate(&with(&of_hills(), stage), pos(9, 50, -1)).expect("no stage fails");
    assert_eq!(*made.lock().unwrap(), [[2, -1]]);
}

#[test]
fn each_stage_reads_its_own_map_and_one_without_has_none() {
    let stage = |name: &'static str, side: Option<u16>, mark: u8| {
        let run = move |context: &StageContext<'_>| {
            let region = context.map(0, 0)?;
            assert_eq!(region, side.map(|_| [mark].into()));
            assert_eq!(context.land().map(0, 0)?, region);
            Ok(())
        };
        Box::new(Planner {
            name,
            side,
            map: Box::new(move |region| {
                assert_eq!(region.stage_seed(), hive_noise::named_seed(7, name));
                Ok(vec![mark])
            }),
            run: Box::new(run),
            made: Arc::default(),
        })
    };
    let generator = Generator::with_game_stages(
        &coasts(),
        vec![
            stage("test:a", Some(1), 1),
            stage("test:none", None, 2),
            stage("test:b", Some(1), 3),
        ],
        vec![stage("test:after", Some(2), 4)],
    );
    generate(&generator, pos(0, 2, 0)).expect("no stage fails");
    assert_eq!(generator.kept_regions(), [3, 3]);
}

#[test]
fn a_map_changes_no_block_of_the_land() {
    for def in [of_hills(), coasts()] {
        let plain = Generator::new(&def);
        let planned = with(&def, planner(16, named, |_| Ok(())));
        for y in 0..4 {
            let at = pos(-3, y, 5);
            let blocks = |generator| -> Vec<_> {
                let chunk = generate(generator, at).expect("no stage fails");
                chunk.blocks().collect()
            };
            assert!(blocks(&plain) == blocks(&planned), "{at:?}");
        }
    }
}

#[test]
fn eight_threads_make_a_region_once() {
    const THREADS: i64 = 8;
    let regions = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&regions);
    let stage = planner(
        256,
        |region| {
            // Long enough for the others to come and find it being made.
            thread::sleep(Duration::from_millis(50));
            named(region)
        },
        move |context| {
            seen.lock().unwrap().push(context.map(0, 0)?);
            Ok(())
        },
    );
    let made = Arc::clone(&stage.made);
    let generator = with(&empty(), stage);
    let start = Barrier::new(THREADS as usize);
    thread::scope(|scope| {
        for x in 0..THREADS {
            let (generator, start) = (&generator, &start);
            scope.spawn(move || {
                start.wait();
                generate(generator, pos(x, 0, 0)).expect("no stage fails");
            });
        }
    });
    assert_eq!(*made.lock().unwrap(), [[0, 0]]);
    let regions = regions.lock().unwrap();
    assert_eq!(regions.len(), THREADS as usize);
    let first = regions[0].as_ref().expect("in the world");
    for region in regions.iter() {
        let region = region.as_ref().expect("in the world");
        assert!(Arc::ptr_eq(first, region));
    }
}

/// The regions that `ask` has a generator make over an empty land, and how
/// many it kept of them with their bytes, after one chunk.
fn made_by(
    bytes: usize,
    ask: impl Fn(&StageContext<'_>) -> Result<(), StageError> + Send + Sync + 'static,
) -> (Vec<[i64; 2]>, [usize; 2]) {
    let stage = planner(1, move |_| Ok(vec![1; bytes]), ask);
    let made = Arc::clone(&stage.made);
    let generator = with(&empty(), stage);
    generate(&generator, pos(0, 0, 0)).expect("no stage fails");
    let made = made.lock().unwrap().clone();
    (made, generator.kept_regions())
}

#[test]
fn a_generator_keeps_4096_regions_and_the_oldest_leaves() {
    let (made, kept) = made_by(1, |context| {
        for dx in 0..=4096 {
            context.map(dx, 0)?;
        }
        // Still there, and then the one that left for the last.
        context.map(1, 0)?;
        context.map(0, 0)?;
        Ok(())
    });
    assert_eq!(made.len(), 4097 + 1);
    assert_eq!(made[4097], [0, 0]);
    assert_eq!(kept, [4096, 4096]);
}

#[test]
fn a_generator_keeps_64_mib_of_regions_of_at_most_1_mib() {
    let (made, kept) = made_by(1 << 20, |context| {
        for dx in 0..=64 {
            context.map(dx, 0)?;
        }
        context.map(1, 0)?;
        context.map(0, 0)?;
        Ok(())
    });
    assert_eq!(made.len(), 65 + 1);
    assert_eq!(made[65], [0, 0]);
    assert_eq!(kept, [64, 64 << 20]);

    let large = planner(2, |_| Ok(vec![0; (1 << 20) + 1]), |_| Ok(()));
    let error = generate(&with(&empty(), large), pos(-1, 0, 2)).expect_err("too large");
    assert_eq!(
        error.to_string(),
        "the stage \"test:planner\" failed: the region (-1, 1) of its map has 1048577 bytes, \
         more than 1048576"
    );
}

#[test]
fn a_region_thrown_away_comes_out_again() {
    let regions = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&regions);
    let stage = planner(
        8,
        |region| {
            let [x, z] = region.position();
            let ground = region.ground(x * 256, z * 256).expect("hills");
            Ok(ground.height.to_le_bytes().to_vec())
        },
        move |context| {
            seen.lock().unwrap().push(context.map(0, 0)?);
            Ok(())
        },
    );
    let made = Arc::clone(&stage.made);
    let generator = with(&of_hills(), stage);
    let at = pos(-20, 0, 3);
    generate(&generator, at).expect("no stage fails");
    assert_eq!(generator.kept_regions(), [1, 8]);
    generator.forget_columns();
    assert_eq!(generator.kept_regions(), [0, 0]);
    generate(&generator, at).expect("no stage fails");
    assert_eq!(*made.lock().unwrap(), [[-3, 0]; 2]);
    let regions = regions.lock().unwrap();
    assert_eq!(regions[0], regions[1]);
}

#[test]
fn an_error_reaches_every_chunk_that_needs_the_region() {
    let fails = |region: &MapContext<'_>| {
        if region.position() == [1, 0] {
            return Err(region.error("no place for a village"));
        }
        Ok(Vec::new())
    };
    // The chunks of z 5 read the region beside theirs.
    let stage = planner(16, fails, |context| {
        if context.position().z() == 5 {
            context.map(1, 0)?;
        }
        Ok(())
    });
    let made = Arc::clone(&stage.made);
    let generator = with(&empty(), stage);
    let expected = StageError {
        stage: "test:planner".to_owned(),
        why: "no place for a village".to_owned(),
    };
    // Two of the region, one of them in the sky, and one that reads it from
    // the one before.
    for at in [pos(16, 0, 0), pos(31, 900, 15), pos(0, 0, 5)] {
        assert_eq!(generate(&generator, at).err().as_ref(), Some(&expected));
    }
    // And no other.
    generate(&generator, pos(15, 0, 0)).expect("another region");
    generate(&generator, pos(32, 0, 0)).expect("another region");
    let times = made
        .lock()
        .unwrap()
        .iter()
        .filter(|p| **p == [1, 0])
        .count();
    assert_eq!(times, 1, "the error is kept as a region is");
}

#[test]
fn a_map_sees_the_land_alone_and_none_where_there_is_none() {
    let mut inland = coasts();
    let Land::Biomes { layout, .. } = &mut inland.land else {
        unreachable!("biomes");
    };
    layout.sea = None;
    for def in [of_hills(), inland, coasts(), empty()] {
        let answers = Arc::new(Mutex::new(Vec::new()));
        let slot = Arc::clone(&answers);
        // Over two zones of climate and the shores of that sea.
        let places = || (-32..32).flat_map(|z| (-32..32).map(move |x| (x * 37, z * 37)));
        let map = move |region: &MapContext<'_>| {
            let land = region.land();
            let mut answers = slot.lock().unwrap();
            for (x, z) in places() {
                let ground = region.ground(x, z);
                assert_eq!(land.ground(x, z), ground);
                answers.push(ground);
            }
            Ok(Vec::new())
        };
        let generator = with(&def, planner(16, map, |_| Ok(())));
        // In the sky, where the land works nothing out.
        generate(&generator, pos(0, 50, 0)).expect("no stage fails");
        assert_eq!(generator.kept_columns(), 0, "a map fills no column");

        let reference = Generator::new(&def);
        let expected: Vec<Option<Ground>> = places().map(|(x, z)| reference.ground(x, z)).collect();
        assert!(*answers.lock().unwrap() == expected, "{def:?}");
        let some = |of: fn(&Ground) -> bool| expected.iter().flatten().any(of);
        // The cases are what they are named for.
        assert_eq!(some(|_| true), def.land != Land::Empty);
        assert_eq!(some(|g| g.water.is_some()), def == coasts());
    }
}

#[test]
fn regions_end_where_the_world_does() {
    for side in [1_u16, 16, 256] {
        let chunks = i64::from(side);
        let (first, last) = (ChunkPos::MIN / chunks, (ChunkPos::MAX + 1) / chunks - 1);
        // From the region at one corner of the world and from that at the other.
        let run = move |context: &StageContext<'_>| {
            let (own, out) = if context.position().x() < 0 {
                (first, -1)
            } else {
                (last, 1)
            };
            let map = |dx, dz| context.map(dx, dz);
            assert_eq!(map(0, 0)?.as_deref(), Some(&*bytes_of([own; 2])));
            let inwards = bytes_of([own - i64::from(out), own]);
            assert_eq!(map(-out, 0)?.as_deref(), Some(&*inwards));
            let far = if out < 0 { i32::MAX } else { i32::MIN };
            let inwards = bytes_of([own, own + i64::from(far)]);
            assert_eq!(map(0, far)?.as_deref(), Some(&*inwards));
            for (dx, dz) in [(out, 0), (0, out), (i32::MIN, i32::MAX)] {
                assert_eq!(map(dx, dz)?, None);
            }
            Ok(())
        };
        // The first and the last block column of a region are in the world.
        let map = move |region: &MapContext<'_>| {
            for corner in region.position().map(|p| p.checked_mul(chunks * 32)) {
                let start = corner.expect("the world fits an i64");
                let end = start.checked_add(chunks * 32 - 1);
                let ground = region.ground(start, end.expect("the world fits an i64"));
                assert!(ground.is_some());
            }
            named(region)
        };
        let generator = with(&of_hills(), planner(side, map, run));
        for end in [ChunkPos::MIN, ChunkPos::MAX] {
            generate(&generator, pos(end, 50, end)).expect("no stage fails");
        }
    }
}

#[test]
fn a_side_that_is_not_a_power_of_two_up_to_256_panics() {
    for side in [0, 3, 255, 512, u16::MAX] {
        let built = std::panic::catch_unwind(|| with(&empty(), planner(side, named, |_| Ok(()))));
        let why = built.err().expect("refused");
        let why = why.downcast::<String>().expect("a message");
        assert!(why.contains("\"test:planner\" has regions of"), "{why}");
    }
    for side in (0..=8).map(|bits| 1 << bits) {
        with(&empty(), planner(side, named, |_| Ok(())));
    }
}

#[allow(clippy::unnecessary_wraps)] // It is given to `Cells::get_or_make`.
fn bytes(len: usize) -> Result<Arc<[u8]>, StageError> {
    Ok(vec![0; len].into())
}

/// The number of cells kept and their entries, which the cells must agree with.
fn held(cells: &Cells<u8, Arc<[u8]>>) -> [usize; 2] {
    let kept = cells.lock();
    assert_eq!(kept.order.len(), kept.slots.len());
    let sum: usize = kept.slots.values().map(|slot| slot.entries).sum();
    assert_eq!(sum, kept.entries);
    [kept.slots.len(), kept.entries]
}

#[test]
fn the_newest_cell_stays_whatever_its_size() {
    let cells = Cells::new(3, 10);
    let get = |key, len| cells.get_or_make(key, || bytes(len)).expect("made");
    get(0, 4);
    get(1, 30);
    assert_eq!(held(&cells), [1, 30]);
    get(1, 0);
    assert_eq!(held(&cells), [1, 30], "it is there");
    get(2, 1);
    assert_eq!(held(&cells), [1, 1]);
}

#[test]
fn a_cell_that_leaves_while_it_is_filled_is_not_counted() {
    let cells = Cells::new(1, 10);
    // The calls inside stand for other threads, that ask for other keys, and
    // for the first one again once it left.
    let mut again = 0;
    let value = cells.get_or_make(0, || {
        cells.get_or_make(1, || bytes(2))?;
        again = cells.get_or_make(0, || bytes(3))?.len();
        bytes(4)
    });
    assert_eq!((value.expect("made").len(), again), (4, 3));
    assert_eq!(held(&cells), [1, 3], "the second of key 0");

    // And one that is thrown away with all the others.
    let value = cells.get_or_make(5, || {
        cells.clear();
        bytes(4)
    });
    assert_eq!(value.expect("made").len(), 4);
    assert_eq!(held(&cells), [0, 0]);
}

#[test]
fn a_cell_whose_making_panics_is_tried_again() {
    let cells = Cells::new(3, 10);
    let attempts = AtomicUsize::new(0);
    let get = || {
        cells.get_or_make(0, || {
            assert!(attempts.fetch_add(1, Ordering::Relaxed) > 0, "the first");
            bytes(1)
        })
    };
    thread::scope(|scope| scope.spawn(get).join()).expect_err("it panicked");
    assert_eq!(get().expect("made").len(), 1);
    assert_eq!(held(&cells), [1, 1]);
}
