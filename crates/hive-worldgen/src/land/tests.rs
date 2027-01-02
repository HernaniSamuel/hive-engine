use std::sync::Mutex;

use hive_world::{BlockProperties, ChunkBlocks, RegistryBuilder};

use super::*;
use crate::biomes::{Biome, BiomeLayout, Biomes, HighGround};
use crate::generator::{Generator, Land, WorldGenDef};
use crate::stage::{Scripted, StageContext};
use crate::terrain::TerrainDef;
use crate::trees::Trees;

/// Grass, dirt, stone, snow, water, floor and beach.
pub(crate) fn blocks() -> [BlockId; 7] {
    let mut registry = RegistryBuilder::new();
    ["grass", "dirt", "stone", "snow", "water", "floor", "beach"].map(|name| {
        let properties = BlockProperties {
            color: [0.5; 3],
            opaque: true,
            textures: None,
        };
        registry
            .register(&format!("test:{name}"), properties)
            .expect("a new name")
    })
}

pub(crate) fn hills(base_height: f32, amplitude: f32) -> TerrainDef {
    let [surface, soil, rock, ..] = blocks();
    TerrainDef {
        base_height,
        amplitude,
        wavelength: 150.0,
        octaves: 4,
        roughness: 0.5,
        soil_depth: 3,
        surface,
        soil,
        rock,
    }
}

const SEED: u64 = 7;
/// The level of the sea of [`coasts`].
pub(crate) const LEVEL: i64 = 66;

pub(crate) fn of_hills() -> WorldGenDef {
    WorldGenDef {
        seed: SEED,
        land: Land::Hills(hills(20.0, 60.0)),
    }
}

/// Two biomes, one with snow on its heights, and a sea small enough for a few
/// chunks to cross its shores.
pub(crate) fn coasts() -> WorldGenDef {
    let [_, _, stone, snow, water, floor, beach] = blocks();
    let biome = |name: &str, temperature, land, high| Biome {
        name: name.to_owned(),
        temperature,
        humidity: 0.5,
        land,
        high,
    };
    let snowy = HighGround {
        from: 110.0,
        surface: snow,
        soil: snow,
    };
    let peaks = TerrainDef {
        surface: stone,
        ..hills(105.0, 60.0)
    };
    WorldGenDef {
        seed: SEED,
        land: Land::Biomes {
            layout: BiomeLayout {
                size: 256.0,
                blend: 0.12,
                trees: 0.0,
                sea: Some(Sea {
                    level: LEVEL as f32,
                    share: 0.4,
                    size: 512.0,
                    coast: 48.0,
                    depth: 20.0,
                    beach_height: 2,
                    water,
                    floor,
                    beach,
                }),
            },
            biomes: Biomes::new(vec![
                biome("test:peaks", 0.35, peaks, Some(snowy)),
                biome("test:plains", 0.65, hills(72.0, 10.0), None),
            ]),
            trees: Trees::default(),
        },
    }
}

fn pos(x: i64, y: i64, z: i64) -> ChunkPos {
    ChunkPos::new(x, y, z).expect("in range")
}

/// [`StageContext::chunk_ground`] where there is one.
pub(crate) fn chunk_ground(context: &StageContext<'_>, [cx, cz]: [i64; 2]) -> ChunkGround {
    let ground = context.chunk_ground(cx, cz).expect("no stage fails");
    ground.expect("a land, and a column of the world")
}

/// Generates the chunk `at` of `def` with a stage that calls `ask`, and gives
/// what it answered and the generator.
fn asked<T: Send + 'static>(
    def: &WorldGenDef,
    at: ChunkPos,
    ask: impl Fn(&StageContext<'_>) -> T + Send + Sync + 'static,
) -> (T, Generator) {
    let answer = Arc::new(Mutex::new(None));
    let slot = Arc::clone(&answer);
    let stage = Scripted("test:ask", move |context: &StageContext<'_>, _: &mut _| {
        *slot.lock().unwrap() = Some(ask(context));
        Ok(())
    });
    let generator = Generator::with_game_stages(def, Vec::new(), vec![Box::new(stage)]);
    generator
        .generate(at, &mut ChunkBlocks::new())
        .expect("no stage fails");
    let answer = answer.lock().unwrap().take().expect("the stage ran");
    (answer, generator)
}

/// The first chunk column from the origin out whose 1024 grounds are as
/// `wanted` says.
pub(crate) fn find(generator: &Generator, wanted: impl Fn(&[Ground]) -> bool) -> [i64; 2] {
    (0..1600_i64)
        .map(|i| [i % 40 - 20, i / 40 - 20])
        .find(|&chunk| wanted(&grounds(generator, chunk)))
        .expect("a chunk column")
}

/// [`Generator::ground`] of each block column of a chunk column, x fastest.
pub(crate) fn grounds(generator: &Generator, [cx, cz]: [i64; 2]) -> Vec<Ground> {
    (0..32)
        .flat_map(|z| (0..32).map(move |x| (cx * 32 + x, cz * 32 + z)))
        .map(|(x, z)| generator.ground(x, z).expect("a land"))
        .collect()
}

/// That a stage at work on the chunk column `own` is told the ground that
/// [`Generator::ground`] gives of each chunk column of `others`, by both
/// questions, of its context and of the land it may take along.
fn assert_told(def: &WorldGenDef, own: [i64; 2], others: &[[i64; 2]]) {
    let reference = Generator::new(def);
    for &[cx, cz] in others {
        let at = pos(own[0], 2, own[1]);
        let ((single, whole), _) = asked(def, at, move |context| {
            let land = context.land();
            let columns = (0..32_u8).flat_map(|z| (0..32_u8).map(move |x| (x, z)));
            let single: Vec<Ground> = columns
                .clone()
                .map(|(x, z)| {
                    let (x, z) = (cx * 32 + i64::from(x), cz * 32 + i64::from(z));
                    let ground = context.ground(x, z).expect("no stage shapes");
                    assert_eq!(land.ground(x, z), Ok(ground));
                    ground.expect("a land")
                })
                .collect();
            let chunk = chunk_ground(context, [cx, cz]);
            // Twice, for what is worked out once to come back the same.
            let taken = land.chunk_ground(cx, cz).expect("no stage shapes");
            let taken = taken.expect("a land");
            let whole = [&chunk, &chunk, &taken].map(|chunk| {
                columns
                    .clone()
                    .map(|(x, z)| chunk.at(x, z))
                    .collect::<Vec<_>>()
            });
            assert_eq!(
                chunk.lowest(),
                single.iter().map(|g| g.height).min().expect("columns")
            );
            (single, whole)
        });
        let expected = grounds(&reference, [cx, cz]);
        let case = format!("{own:?} about {cx} {cz}");
        assert!(single == expected, "{case}");
        assert!(whole.iter().all(|whole| *whole == expected), "{case}");
    }
}

/// The far corners of the world and a place where its coordinates are large.
const EDGES: [[i64; 2]; 3] = [
    [ChunkPos::MIN, ChunkPos::MIN],
    [ChunkPos::MAX, ChunkPos::MAX],
    [ChunkPos::MIN, ChunkPos::MAX],
];

#[test]
fn a_stage_is_told_the_ground_of_the_hills() {
    let def = of_hills();
    let places = [[0, 0], [-3, 5], [-40, -1]];
    for own in places.into_iter().chain(EDGES) {
        assert_told(&def, own, &places);
        assert_told(&def, own, &EDGES);
    }
    let ground = Generator::new(&def).ground(-3, 5).expect("hills");
    assert_eq!((ground.biome, ground.water), (None, None));
    assert_eq!(ground.surface, blocks()[0]);
}

#[test]
fn a_stage_is_told_the_ground_inland_on_a_coast_and_at_sea() {
    let def = coasts();
    let generator = Generator::new(&def);
    let [grass, _, stone, snow, _, floor, beach] = blocks();
    let inland = find(&generator, |g| {
        let has = |id| g.iter().any(|g| g.surface == id);
        has(grass) && has(stone) && has(snow) && !has(beach) && !has(floor)
    });
    let coast = find(&generator, |g| {
        let has = |id| g.iter().any(|g| g.surface == id);
        has(floor) && has(beach) && (has(grass) || has(stone))
    });
    let sea = find(&generator, |g| g.iter().all(|g| g.height < LEVEL - 10));
    let all = [inland, coast, sea];
    for own in all.into_iter().chain(EDGES) {
        assert_told(&def, own, &all);
        assert_told(&def, own, &EDGES);
    }
    // At negative positions, or an `/` for a `div_euclid` would pass.
    assert!(all.iter().any(|[x, z]| *x < 0 || *z < 0), "{all:?}");
    for ground in all.iter().flat_map(|&at| grounds(&generator, at)) {
        let wet = ground.height < LEVEL;
        assert_eq!(ground.water, wet.then_some(LEVEL));
        assert_eq!(ground.surface == floor, wet, "{ground:?}");
        assert!(ground.biome.is_some());
    }
}

#[test]
fn only_the_chunk_s_own_column_is_kept() {
    for def in [of_hills(), coasts()] {
        // High above the land, whose own stage then works nothing out.
        let sky = pos(-2, 50, 3);
        let kept = |ask: fn(&StageContext<'_>)| asked(&def, sky, ask).1.kept_columns();
        assert_eq!(kept(|_| ()), 0);
        // Far ones, and the one beside it.
        let far = kept(|context| {
            for (x, z) in [(5000, -5000), (-33, 96), (-65, 96)] {
                context.ground(x, z).expect("no stage shapes");
            }
            chunk_ground(context, [-1, 3]).at(0, 0);
            chunk_ground(context, [700, 9]).lowest();
        });
        assert_eq!(far, 1, "-33 is in the chunk's own column");
        assert_eq!(kept(|c| assert!(c.ground(-65, 96).is_ok())), 0);
        assert_eq!(kept(|c| drop(chunk_ground(c, [-1, 3]))), 0);
        assert_eq!(kept(|c| assert!(c.ground(-64, 127).is_ok())), 1);
        assert_eq!(kept(|c| drop(chunk_ground(c, [-2, 3]))), 1);
    }
}

#[test]
fn a_kept_column_is_read_and_not_worked_out() {
    let survey = Survey::of_hills(Arc::new(Hills::new(1, hills(20.0, 60.0))), 0);
    // One that the noise would not give, to tell where an answer is from.
    let column = survey.columns().get_or_make([4, -4], || {
        Ok(Column::new(|x, _| ColumnSpot {
            height: 1000 + i32::from(x),
            biome: 0,
            beach: false,
            top: None,
        }))
    });
    column.expect("made");
    let own = pos(0, 0, 0);
    // Nor is it asked what the stages made of it.
    let shape = |_| unreachable!("the column is kept");
    let ground = survey.ground_from(own, 4 * 32 + 7, -4 * 32, shape);
    assert_eq!(ground.expect("kept").height, 1007);
    let chunk = survey.chunk_ground(own, [4, -4], shape).expect("kept");
    let chunk = chunk.expect("in the world");
    assert_eq!(chunk.at(7, 0).height, 1007);
    assert_eq!(chunk.lowest(), 1000);
}

#[test]
fn a_chunk_column_outside_the_world_has_no_ground() {
    let (answers, _) = asked(&coasts(), pos(0, 0, 0), |context| {
        [
            [ChunkPos::MAX + 1, 0],
            [0, ChunkPos::MIN - 1],
            [i64::MIN, 0],
            [0, i64::MAX],
        ]
        .map(|[cx, cz]| matches!(context.chunk_ground(cx, cz), Ok(None)))
    });
    assert_eq!(answers, [true; 4]);
    // Every block column is in the world.
    let (ends, generator) = asked(&coasts(), pos(0, 0, 0), |context| {
        [(i64::MIN, i64::MAX), (i64::MAX, i64::MIN)]
            .map(|(x, z)| context.ground(x, z).expect("no stage shapes"))
    });
    assert_eq!(ends[0], generator.ground(i64::MIN, i64::MAX));
    assert_eq!(ends[1], generator.ground(i64::MAX, i64::MIN));
}

#[test]
#[should_panic(expected = "(32, 0) is not in a chunk")]
fn a_local_position_outside_the_chunk_panics() {
    let survey = Survey::of_hills(Arc::new(Hills::new(1, hills(20.0, 60.0))), 0);
    let chunk = survey.chunk_ground(pos(0, 0, 0), [0, 0], |_| Ok(None));
    chunk.expect("no stage shapes").expect("a land").at(32, 0);
}
