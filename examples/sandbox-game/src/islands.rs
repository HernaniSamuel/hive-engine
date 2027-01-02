//! The sandbox's floating islands: `sandbox:islands`, a stage of generation the
//! game writes itself (ADRs 0055 to 0057). They hang over the
//! land and the sea of the world of biomes, nearly flat on top and of stone
//! below, with the surface of the biome they are over: grass over the plains,
//! white frost over the tundra. `terrain.rs` declares the stage beside the
//! slider of the same name, which makes the islands larger or fewer, and asks
//! for it.
//!
//! # How it is made
//!
//! Three noises over the plane, each with a seed of its own, say for each block
//! column whether there is an island and from where to where it goes: a *mask*,
//! which is an island where it is above a threshold that the slider lowers, and
//! whose excess makes it thicker, a *middle*, the height the island hangs at, and
//! a *rough* underside. A column depends on its place alone, so an island comes
//! out whole whichever chunks are made, in whatever order.
//!
//! The stage runs after the trees and writes only over air: a mountain or a pine
//! that reaches an island goes through it.
//!
//! Change a number and save with the game open, and the islands change, while an
//! edited chunk stays as it is. Before such a change is given to players, raise
//! [`VERSION`].
//!
//! Like `trees.rs` it takes only the blocks from the rest of the game, and names
//! biomes of `biomes.rs`. It uses only math that is exact everywhere (ADR 0019).

use std::collections::{BTreeMap, VecDeque};

use hive_api::{
    BiomeId, BlockId, CHUNK_SIZE, ChunkGround, LocalPos, StageChunk, StageDef, StageId, StageWorld,
};
use hive_noise::{Fractal, named_seed};

use super::Blocks;

/// Blocks on a side of a chunk.
const CHUNK: i64 = CHUNK_SIZE as i64;
/// The same, as a local position counts.
const SIDE: u8 = CHUNK_SIZE as u8;

/// Raise it when the islands of a released game change: what players built is
/// then kept with the islands it was built on (ADR 0057).
const VERSION: u32 = 1;

// The M23a plan's numbers, looked at in the scenes of the world of biomes, in
// blocks but for the thresholds and a noise's octaves and roughness, which follow
// its wavelength. The mask's wavelength was 260 there: an island then hung right
// under the start of the scene `biomes` and hid the land it is there to show.
const MASK: (f64, u8, f64) = (320.0, 4, 0.5);
const MIDDLE: (f64, u8, f64) = (900.0, 2, 0.5);
const ROUGH: (f64, u8, f64) = (40.0, 3, 0.6);

/// What the mask must pass for an island, with the slider just above 0 and at 1.
/// The noise goes from -1 to 1, and is rarely near its ends.
const THRESHOLD: (f64, f64) = (0.6, 0.22);

/// The mean height of an island's middle, and how far the noise moves it. Over
/// most of the land, which is below 100 but for the mountains, which reach 280.
const MIDDLE_HEIGHT: f64 = 232.0;
const MIDDLE_SWING: f64 = 14.0;

/// How fast the top rises over the middle with the mask's excess, and how far
/// at most: a slope at the rim, and flat ground to stand on inside.
const TOP_SLOPE: f64 = 24.0;
const TOP_RISE: f64 = 8.0;

/// The same for the underside, and what its noise adds at most, which comes in
/// over the first [`RIM`] of the mask's excess.
const DROP_SLOPE: f64 = 150.0;
const DROP: f64 = 44.0;
const RIM: f64 = 0.1;
const ROUGH_DROP: f64 = 80.0;

/// The highest and the lowest block an island can have, from the numbers above
/// (the rough noise, from -1 to 1, goes from 0 to 2 there). A chunk beyond them
/// is left without looking further, as most are. The lowest is one less, for what
/// the sum is rounded by.
const HIGHEST: i64 = (MIDDLE_HEIGHT + MIDDLE_SWING + TOP_RISE) as i64;
pub(super) const LOWEST: i64 =
    (MIDDLE_HEIGHT - MIDDLE_SWING - DROP - 2.0 * ROUGH_DROP * RIM) as i64 - 1;

// A `Span` holds them as `i16`.
const _: () = assert!(LOWEST > i16::MIN as i64 && HIGHEST < i16::MAX as i64);

/// The chunk columns a copy keeps: more than the some 900 within 17 chunks, what
/// the largest view distance loads, so that chunks above each other find theirs.
/// One with islands takes 6 KiB, and one without, as most are, next to nothing.
const KEPT: usize = 1024;

/// The stage, for [`Setup::stage`](hive_api::Setup::stage). Its value is the
/// slider's, above 0 and at most 1: at 0 the game does not list the stage.
pub(super) fn declaration() -> StageDef {
    StageDef {
        name: "sandbox:islands".to_owned(),
        version: VERSION,
        values: vec!["amount".to_owned()],
        ..StageDef::default()
    }
}

/// The part of a block column that is an island: none if `bottom` is above
/// `top`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Span {
    bottom: i16,
    top: i16,
    /// The block at `top`.
    surface: BlockId,
}

/// The spans of a chunk column, x fastest, then z; `None` if it has no island.
type Spans = Option<Box<[Span]>>;

/// The islands of one world: the noises, and the block each biome has on top.
#[derive(Debug)]
struct Shape {
    mask: Fractal,
    middle: Fractal,
    rough: Fractal,
    threshold: f64,
    /// By [`BiomeId`].
    surfaces: Vec<BlockId>,
    stone: BlockId,
    /// The chunk columns worked out, and their places from the oldest on: at
    /// most [`KEPT`].
    kept: BTreeMap<[i64; 2], Spans>,
    order: VecDeque<[i64; 2]>,
}

impl Shape {
    /// The islands of the stage seeded with `seed`, `amount` of them, in a world
    /// of `biomes`.
    fn new(seed: u64, amount: f64, biomes: &[String], blocks: Blocks) -> Self {
        let noise = |name, (wavelength, octaves, roughness)| {
            Fractal::new(named_seed(seed, name), wavelength, octaves, roughness)
        };
        let (fewest, most) = THRESHOLD;
        Self {
            mask: noise("mask", MASK),
            middle: noise("middle", MIDDLE),
            rough: noise("rough", ROUGH),
            threshold: fewest - (fewest - most) * amount,
            surfaces: biomes.iter().map(|name| surface(name, blocks)).collect(),
            stone: blocks.stone,
            kept: BTreeMap::new(),
            order: VecDeque::new(),
        }
    }

    /// The bottom and the top block of the island in the block column `(x, z)`.
    fn heights(&self, x: i64, z: i64) -> Option<(i64, i64)> {
        // Exact up to 2^53 blocks, beyond which the land has no detail either.
        let (x, z) = (x as f64, z as f64);
        let m = self.mask.sample(x, z) - self.threshold;
        if m <= 0.0 {
            return None;
        }
        let middle = MIDDLE_HEIGHT + MIDDLE_SWING * self.middle.sample(x, z);
        let top = middle + (TOP_SLOPE * m).min(TOP_RISE);
        let rough = ROUGH_DROP * m.min(RIM) * (1.0 + self.rough.sample(x, z));
        let bottom = middle - (DROP_SLOPE * m).min(DROP) - rough;
        Some((bottom.floor() as i64, top.floor() as i64))
    }

    /// The spans of the chunk column `(cx, cz)`, kept or worked out. `ground`
    /// gives its ground, and is asked only if there is an island.
    fn spans(
        &mut self,
        cx: i64,
        cz: i64,
        ground: impl FnOnce() -> Option<ChunkGround>,
    ) -> Option<&[Span]> {
        let place = [cx, cz];
        if !self.kept.contains_key(&place) {
            if self.order.len() == KEPT
                && let Some(oldest) = self.order.pop_front()
            {
                self.kept.remove(&oldest);
            }
            let spans = self.work_out(place, ground);
            self.order.push_back(place);
            self.kept.insert(place, spans);
        }
        self.kept.get(&place)?.as_deref()
    }

    fn work_out(&self, [cx, cz]: [i64; 2], ground: impl FnOnce() -> Option<ChunkGround>) -> Spans {
        let places = || (0..SIDE).flat_map(|z| (0..SIDE).map(move |x| (x, z)));
        let heights: Vec<_> = places()
            .map(|(x, z)| self.heights(cx * CHUNK + i64::from(x), cz * CHUNK + i64::from(z)))
            .collect();
        if heights.iter().all(Option::is_none) {
            return None;
        }
        let ground = ground();
        let spans = places().zip(heights).map(|((x, z), heights)| {
            // No block is between 1 and 0.
            let (bottom, top) = heights.unwrap_or((1, 0));
            let biome = ground.as_ref().and_then(|ground| ground.at(x, z).biome);
            Span {
                // Within `LOWEST` and `HIGHEST`.
                bottom: bottom as i16,
                top: top as i16,
                surface: self.surface(biome),
            }
        });
        Some(spans.collect())
    }

    /// The top block of an island over `biome`.
    fn surface(&self, biome: Option<BiomeId>) -> BlockId {
        biome
            .and_then(|biome| self.surfaces.get(biome.index()))
            .copied()
            .unwrap_or(self.stone)
    }
}

/// The top block of an island over the biome called `biome`, which is the
/// surface `biomes.rs` gives it: not the block of the ground below, which may be
/// a beach or the bed of a sea. Over the mountains, and a biome of another
/// module, an island is all stone.
fn surface(biome: &str, blocks: Blocks) -> BlockId {
    match biome {
        "sandbox:plains" | "sandbox:forest" => blocks.grass,
        "sandbox:desert" => blocks.sand,
        "sandbox:tundra" => blocks.frost,
        _ => blocks.stone,
    }
}

/// The code of the stage.
#[derive(Debug)]
pub(super) struct Islands {
    /// The stage it is the code of.
    pub(super) id: StageId,
    blocks: Blocks,
    /// That of the world this copy was started for.
    shape: Option<Shape>,
}

impl Islands {
    /// The code of the stage `id` over `blocks`, not yet started.
    pub(super) fn new(id: StageId, blocks: Blocks) -> Self {
        Self {
            id,
            blocks,
            shape: None,
        }
    }

    /// [`Stages::copy`](hive_api::Stages::copy).
    pub(super) fn copy(&self) -> Self {
        Self::new(self.id, self.blocks)
    }

    /// [`Stages::start`](hive_api::Stages::start).
    pub(super) fn start(&mut self, world: &StageWorld) {
        let stage = world.stages.iter().find(|stage| stage.stage == self.id);
        self.shape = stage.map(|stage| {
            let amount = stage.values.first().copied().unwrap_or(0.0);
            Shape::new(stage.seed, amount.into(), &world.biomes, self.blocks)
        });
    }

    /// [`Stages::run`](hive_api::Stages::run).
    pub(super) fn run(&mut self, chunk: &mut StageChunk<'_>) {
        let at = chunk.position();
        let first = at.y() * CHUNK;
        if first > HIGHEST || first + CHUNK <= LOWEST {
            return;
        }
        // Inside a mountain there is no air to write over.
        if chunk.uniform().is_some_and(|block| block != BlockId::AIR) {
            return;
        }
        let Some(shape) = &mut self.shape else {
            return;
        };
        let stone = self.blocks.stone;
        let Some(spans) = shape.spans(at.x(), at.z(), || chunk.chunk_ground(at.x(), at.z())) else {
            return;
        };
        let places = (0..SIDE).flat_map(|z| (0..SIDE).map(move |x| (x, z)));
        for ((x, z), span) in places.zip(spans) {
            let top = i64::from(span.top);
            for y in i64::from(span.bottom).max(first)..=top.min(first + CHUNK - 1) {
                // Within the chunk, by the range.
                let Some(local) = LocalPos::new(x, (y - first) as u8, z) else {
                    continue;
                };
                if chunk.get(local) == BlockId::AIR {
                    chunk.set(local, if y == top { span.surface } else { stone });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::collections::BTreeSet;

    use hive::{Runner, TickRate, WorldPos};
    use hive_api::{ChunkPos, Game, Ground, MapPart, Setup, StageHost, StageReply, StageStart};

    use super::*;
    use crate::terrain::tests::id_of;
    use crate::{Opening, Sandbox, WorldKind, create, options, terrain};

    /// The stage's seed in the sandbox's default world, whose seed is 7.
    fn stage_seed() -> u64 {
        named_seed(7, "sandbox:islands")
    }

    /// The islands' formula written again, with its numbers in place and no
    /// chunk, nothing kept and no bounds: what the stage is compared with, block
    /// by block.
    struct Slow {
        mask: Fractal,
        middle: Fractal,
        rough: Fractal,
    }

    impl Slow {
        fn new() -> Self {
            let seed = stage_seed();
            Self {
                mask: Fractal::new(named_seed(seed, "mask"), 320.0, 4, 0.5),
                middle: Fractal::new(named_seed(seed, "middle"), 900.0, 2, 0.5),
                rough: Fractal::new(named_seed(seed, "rough"), 40.0, 3, 0.6),
            }
        }

        /// Whether the block at `(x, y, z)` is the top one of an island, with
        /// the slider at 1; `None` if it is of none.
        fn is_top(&self, x: i64, y: i64, z: i64) -> Option<bool> {
            let (x, y, z) = (x as f64, y as f64, z as f64);
            let m = self.mask.sample(x, z) - (0.6 - 0.38);
            if m <= 0.0 {
                return None;
            }
            let middle = 232.0 + 14.0 * self.middle.sample(x, z);
            let top = (middle + f64::min(24.0 * m, 8.0)).floor();
            let under = f64::min(150.0 * m, 44.0)
                + 80.0 * f64::min(m, 0.1) * (1.0 + self.rough.sample(x, z));
            ((middle - under).floor() <= y && y <= top).then_some(y >= top)
        }
    }

    /// What the game declares for the world of biomes: its blocks, and the name
    /// and the surface of each biome, sorted by name as the engine sorts them.
    fn declared() -> (Blocks, Vec<(String, BlockId)>) {
        let mut setup = Setup::new(TickRate::DEFAULT);
        let mut game = Sandbox::new(WorldKind::Biomes);
        game.init(&mut setup).unwrap();
        let biomes = setup.into_declarations().biomes;
        let mut biomes: Vec<_> = biomes
            .into_iter()
            .map(|biome| (biome.name, biome.land.surface))
            .collect();
        biomes.sort_by(|(a, _), (b, _)| a.cmp(b));
        (game.blocks.unwrap(), biomes)
    }

    /// A chunk of air over a land of many narrow strips, each of another biome
    /// and the last of none, which counts how often a chunk column's ground is
    /// asked for.
    #[derive(Default)]
    struct Strips(Cell<u32>);

    /// The biome of the block column `(x, z)` of [`Strips`], of five.
    fn strip(x: i64, z: i64) -> Option<usize> {
        let strip = (x.div_euclid(7) + z.div_euclid(5)).rem_euclid(6) as usize;
        (strip < 5).then_some(strip)
    }

    impl StageHost for Strips {
        fn blocks(&self, _: &mut Vec<u8>) {
            panic!("the chunk is all air, which the stage was told");
        }

        fn ground(&self, _: i64, _: i64) -> Option<Ground> {
            panic!("the stage asks for whole chunk columns");
        }

        fn chunk_ground(&self, cx: i64, cz: i64) -> Option<ChunkGround> {
            self.0.set(self.0.get() + 1);
            Some(ChunkGround::new(|x, z| Ground {
                height: 62,
                biome: strip(cx * CHUNK + i64::from(x), cz * CHUNK + i64::from(z))
                    .map(|biome| BiomeId::new(biome as u16)),
                water: None,
                // What an island does not take its surface from.
                surface: BlockId::new(6),
            }))
        }

        fn map(&self, _: i32, _: i32, _: u32) -> Option<MapPart> {
            panic!("the stage has no map");
        }
    }

    /// The stage started for the default world, with the slider at 1.
    fn started() -> Islands {
        let (blocks, biomes) = declared();
        let mut stage = Islands::new(StageId::new(0), blocks);
        stage.start(&StageWorld {
            seed: 7,
            biomes: biomes.into_iter().map(|(name, _)| name).collect(),
            stages: vec![StageStart {
                stage: StageId::new(0),
                seed: stage_seed(),
                values: vec![1.0],
            }],
        });
        stage
    }

    /// What `stage` makes of the chunk at `position`, given as `uniform`.
    fn run(
        stage: &mut Islands,
        host: &Strips,
        [x, y, z]: [i64; 3],
        uniform: BlockId,
    ) -> StageReply {
        let position = ChunkPos::new(x, y, z).unwrap();
        let mut chunk = StageChunk::new(host, position, 0, Some(uniform));
        stage.run(&mut chunk);
        chunk.into_reply()
    }

    /// Two places with islands, one across x and z of 0 and below: made chunk by
    /// chunk in one order and in the other, they are those of the formula at
    /// every block, across the borders, with the surface of each column's biome
    /// on top, of stone where there is none.
    #[test]
    fn islands_are_whole_across_the_borders_of_chunks() {
        let slow = Slow::new();
        let (blocks, biomes) = declared();
        assert_eq!(biomes.len(), 5);
        let host = Strips::default();
        for (columns_x, columns_z) in [(19..23, 9..12), (-32..-28, -4..1)] {
            let places: Vec<[i64; 3]> = columns_x
                .flat_map(|cx| columns_z.clone().map(move |cz| (cx, cz)))
                // From under the lowest island to over the highest.
                .flat_map(|(cx, cz)| (3..9).map(move |cy| [cx, cy, cz]))
                .collect();
            let mut made = started();
            let forward: Vec<_> = places
                .iter()
                .map(|&place| run(&mut made, &host, place, BlockId::AIR))
                .collect();
            let mut again = started();
            let mut backward: Vec<_> = places
                .iter()
                .rev()
                .map(|&place| run(&mut again, &host, place, BlockId::AIR))
                .collect();
            backward.reverse();
            assert!(forward == backward);

            let mut with_islands = BTreeSet::new();
            let mut tops = BTreeSet::new();
            for ([cx, cy, cz], reply) in places.iter().zip(&forward) {
                let first = [cx * CHUNK, cy * CHUNK, cz * CHUNK];
                let mut wanted = Vec::with_capacity(2 * 32 * 32 * 32);
                for y in first[1]..first[1] + CHUNK {
                    for z in first[2]..first[2] + CHUNK {
                        for x in first[0]..first[0] + CHUNK {
                            let block = match slow.is_top(x, y, z) {
                                None => BlockId::AIR,
                                Some(false) => blocks.stone,
                                Some(true) => {
                                    let top = strip(x, z).map_or(blocks.stone, |b| biomes[b].1);
                                    tops.insert(top);
                                    top
                                }
                            };
                            wanted.extend_from_slice(&(block.index() as u16).to_le_bytes());
                        }
                    }
                }
                if wanted.iter().all(|&byte| byte == 0) {
                    assert_eq!(*reply, StageReply::Untouched, "{cx}, {cy}, {cz}");
                } else {
                    with_islands.insert([*cx, *cy, *cz]);
                    // Without the blocks in the message.
                    assert!(
                        *reply == StageReply::Blocks(wanted),
                        "the chunk {cx}, {cy}, {cz}"
                    );
                }
            }
            // The places have what they are here for: an island in chunks beside
            // and over each other, and every surface.
            assert!(
                with_islands.iter().any(|&[x, y, z]| {
                    [[x + 1, y, z], [x, y + 1, z], [x, y, z + 1]]
                        .iter()
                        .all(|next| with_islands.contains(next))
                }),
                "{with_islands:?}"
            );
            assert_eq!(
                tops,
                BTreeSet::from([blocks.grass, blocks.sand, blocks.frost, blocks.stone])
            );
        }
    }

    /// A copy asks for the ground of a chunk column once, and not where there is
    /// no island or no air. It keeps so many columns, lets go of the oldest, and
    /// makes that one the same again; another start forgets them all.
    #[test]
    fn a_copy_keeps_the_columns_it_worked_out_last() {
        let host = Strips::default();
        let mut stage = started();
        // Over the plains near the start: an island's top and its underside.
        let (upper, lower) = ([21, 7, 10], [21, 6, 10]);
        let first = run(&mut stage, &host, upper, BlockId::AIR);
        assert!(matches!(first, StageReply::Blocks(_)));
        assert!(run(&mut stage, &host, lower, BlockId::AIR) != StageReply::Untouched);
        assert_eq!(host.0.get(), 1);
        let kept = |stage: &Islands| {
            let shape = stage.shape.as_ref().unwrap();
            assert_eq!(shape.kept.len(), shape.order.len());
            (shape.kept.len(), shape.kept.contains_key(&[21, 10]))
        };
        assert_eq!(kept(&stage), (1, true));

        // All rock, and far from the heights of the islands: nothing is asked
        // or worked out.
        for (place, uniform) in [
            ([22, 7, 10], stage.blocks.stone),
            ([22, 2, 10], BlockId::AIR),
            ([22, 100, 10], BlockId::AIR),
        ] {
            let reply = run(&mut stage, &host, place, uniform);
            assert_eq!(reply, StageReply::Untouched);
        }
        // No island, by the landing.
        assert_eq!(
            run(&mut stage, &host, [18, 7, 10], BlockId::AIR),
            StageReply::Untouched
        );
        assert_eq!((host.0.get(), kept(&stage)), (1, (2, true)));

        // The other columns, one fewer than it keeps and then one more.
        for cz in 1000..1000 + KEPT as i64 - 2 {
            run(&mut stage, &host, [0, 7, cz], BlockId::AIR);
        }
        assert_eq!(kept(&stage), (KEPT, true));
        run(&mut stage, &host, [1, 7, 0], BlockId::AIR);
        assert_eq!(kept(&stage), (KEPT, false));
        let asked = host.0.get();
        assert!(run(&mut stage, &host, upper, BlockId::AIR) == first);
        assert_eq!((host.0.get(), kept(&stage)), (asked + 1, (KEPT, true)));

        let (_, biomes) = declared();
        let mut world = StageWorld {
            seed: 7,
            biomes: biomes.into_iter().map(|(name, _)| name).collect(),
            stages: vec![StageStart {
                stage: StageId::new(0),
                seed: stage_seed(),
                values: vec![1.0],
            }],
        };
        stage.start(&world);
        assert_eq!(kept(&stage), (0, false));
        // Another seed has other islands.
        world.stages[0].seed += 1;
        stage.start(&world);
        assert!(run(&mut stage, &host, upper, BlockId::AIR) != first);
    }

    /// The slider makes islands larger and more, each around the smaller one,
    /// and the heights that skip a chunk hold them all.
    #[test]
    fn a_higher_slider_gives_larger_islands() {
        let (blocks, _) = declared();
        let shapes =
            [0.01, 0.25, 0.5, 1.0].map(|amount| Shape::new(stage_seed(), amount, &[], blocks));
        let mut columns = [0; 4];
        for x in (-4000..4000).step_by(16) {
            for z in (-4000..4000).step_by(16) {
                let mut smaller = None;
                for (shape, columns) in shapes.iter().zip(&mut columns) {
                    let heights = shape.heights(x, z);
                    if let Some((bottom, top)) = heights {
                        *columns += 1;
                        assert!(LOWEST <= bottom && bottom <= top && top <= HIGHEST);
                    }
                    if let Some((bottom, top)) = smaller {
                        let (lower, higher) = heights.expect("where the smaller one is");
                        assert!(lower <= bottom && top <= higher, "at {x}, {z}");
                    }
                    smaller = heights;
                }
            }
        }
        assert!(columns[0] > 0, "{columns:?}");
        assert!(columns.is_sorted_by(|a, b| 2 * a < *b), "{columns:?}");
    }

    /// No island is over the place the window lands a player at, nor within 32
    /// blocks of it, with the slider anywhere: the largest islands are at 1.
    #[test]
    fn no_island_is_over_the_landing() {
        let slow = Slow::new();
        let landing = terrain::BIOMES_LANDING.position.floor().as_i64vec3();
        for x in landing.x - 32..=landing.x + 32 {
            for z in landing.z - 32..=landing.z + 32 {
                for y in LOWEST..=HIGHEST {
                    assert_eq!(slow.is_top(x, y, z), None, "{x}, {y}, {z}");
                }
            }
        }
    }

    /// The world of biomes flying over `(x, z)` at the height of the islands, at
    /// 4 chunks, with the slider at `amount`, all loaded.
    fn loaded(x: i64, z: i64, amount: f32) -> Runner<Sandbox> {
        let asked = options(WorldKind::Biomes, Opening::View)
            .with("view_distance", "4")
            .with("view", &format!("{x},208,{z},0,0"));
        let mut r = Runner::new(create(&asked), TickRate::DEFAULT).unwrap();
        r.input_param(id_of(&r, "sandbox:islands"), amount);
        r.step();
        r.finish_loading();
        r
    }

    /// Where a mountain and the pines on it reach into an island, every block of
    /// them is as without islands, and the island has the air alone.
    #[test]
    fn no_island_writes_over_the_land_or_a_tree() {
        // Found by a search of the default world: few mountains are as high as
        // an island with pines as high.
        let (x, z) = (-2752, 6688);
        let slow = Slow::new();
        let (with, without) = (loaded(x, z, 1.0), loaded(x, z, 0.0));
        let blocks = with.simulation().game().blocks.unwrap();
        let (mut island, mut land, mut tree) = (0, 0, 0);
        for x in x - 64..x + 64 {
            for z in z - 64..z + 64 {
                // A chunk under and over them too.
                for y in LOWEST - 32..HIGHEST + 32 {
                    let at = WorldPos::new(x, y, z);
                    let (got, before) = (with.world().block(at), without.world().block(at));
                    let is_top = slow.is_top(x, y, z);
                    if before != BlockId::AIR || is_top.is_none() {
                        assert_eq!(got, before, "at {at:?}");
                    } else {
                        island += 1;
                        assert_ne!(got, BlockId::AIR, "at {at:?}");
                        assert!(is_top == Some(true) || got == blocks.stone, "at {at:?}");
                    }
                    if is_top.is_some() && before != BlockId::AIR {
                        if [blocks.wood, blocks.needles].contains(&before) {
                            tree += 1;
                        } else {
                            land += 1;
                        }
                    }
                }
            }
        }
        assert!(
            island > 1000 && land > 1000 && tree > 0,
            "{island} blocks of islands, {land} of land and {tree} of trees in them"
        );
    }

    /// In the world the engine makes, an island has on top the surface of the
    /// biome it is over: near the start over the plains and the mountains, and
    /// farther over a desert and a tundra.
    #[test]
    fn an_island_has_the_surface_of_the_biome_it_is_over() {
        /// Picks one of the game's blocks.
        type Surface = fn(Blocks) -> BlockId;
        let slow = Slow::new();
        let places: [(i64, i64, Surface); 4] = [
            (680, 340, |b| b.grass),
            (390, 300, |b| b.stone),
            (-952, -56, |b| b.sand),
            (1096, -696, |b| b.frost),
        ];
        for (x, z, surface) in places {
            let r = loaded(x, z, 1.0);
            let blocks = r.simulation().game().blocks.unwrap();
            let top = (LOWEST..=HIGHEST)
                .find(|&y| slow.is_top(x, y, z) == Some(true))
                .unwrap_or_else(|| panic!("no island at {x}, {z}"));
            let block = |y| r.world().block(WorldPos::new(x, y, z));
            assert_eq!(block(top), surface(blocks), "at {x}, {z}");
            assert_eq!(block(top - 1), blocks.stone, "at {x}, {z}");
            assert_eq!(block(top + 1), BlockId::AIR, "at {x}, {z}");
        }
    }
}
