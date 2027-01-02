//! The sandbox's villages and the roads between them: `sandbox:villages`, a
//! stage of generation the game writes itself, with a map of its own and a say
//! in the ground (ADRs 0059 and 0060). It is the model of a stage that plans
//! more than one chunk can see; `islands.rs` is that of one that needs no plan.
//! `terrain.rs` declares it beside the slider of the same name, which makes the
//! villages fewer, and asks for it.
//!
//! # How it is made
//!
//! The world is cut into *cells* of 512 blocks, each a region of the stage's
//! map, and a cell has one village at most.
//!
//! - **`map` plans a cell.** Of a few places drawn in it, the flattest dry one
//!   that is not in the mountains is the village's. A road joins it to the
//!   village of each of the four cells beside it: the cheapest way over a grid
//!   of points, where climbing costs and water is closed, made smoother after.
//!   A road keeps within the two cells it joins and is worked out as from the
//!   western or the northern one, so both find the same, and what a cell needs
//!   is all in its own region: its village and the roads to it.
//! - **`shape` lays both into the ground**: a round, flat clearing and the bed
//!   of each road, with dirt on top, where no tree grows, and a slope beside
//!   them. The engine lays its soil, rock and sea on that, and tells every other
//!   stage the same ground.
//! - **`run` writes the huts** on the clearing, the only blocks of it all.
//!
//! What a cell, a chunk column or a chunk gets depends on the definition and its
//! place alone. A copy keeps the last regions it read, decoded, since many
//! chunks read each.
//!
//! Change a number and save with the game open, and the villages change, while
//! an edited chunk stays as it is. Before such a change is given to players,
//! raise [`VERSION`].
//!
//! Like `trees.rs` it takes only the blocks from the rest of the game, and names
//! a biome of `biomes.rs`. It uses only math that is exact everywhere (ADR
//! 0019): integers to choose, and of floats the four operations, `sqrt` and
//! `floor`.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, VecDeque};

use hive_api::{
    BiomeId, BlockId, CHUNK_SIZE, Grid, LocalPos, MapRegion, ShapeColumn, StageChunk, StageDef,
    StageId, StageWorld,
};
use hive_noise::{mix, named_seed};

use super::Blocks;

/// Blocks on a side of a chunk.
const CHUNK: i64 = CHUNK_SIZE as i64;
/// The same, as a local position counts.
const SIDE: u8 = CHUNK_SIZE as u8;

/// Raise it when the villages of a released game change: what players built is
/// then kept with the villages it was built among (ADR 0057).
const VERSION: u32 = 1;

// The numbers from here on are the M23b plan's, from its prototype, but where
// one says otherwise. Lengths are in blocks.

/// A cell's side, in chunks: a region of the map.
const CELL_CHUNKS: u16 = 16;
/// The same in blocks.
const CELL: i64 = CELL_CHUNKS as i64 * CHUNK;

/// The most the ground is moved by. Over 64 cells of the default world the
/// numbers below move it by 6 at most.
const LIMIT: u16 = 16;

/// The places tried for a cell's village, and how far from the cell's border
/// they are at least: the clearing and its edge, and room for a road to turn.
const TRIES: usize = 8;
const BORDER: i64 = 96;
/// The ground looked at around a place: so many columns a side, so far apart,
/// which is the width of the clearing.
const SURVEY: u32 = 5;
const SURVEY_STEP: u32 = 12;
/// How much the heights of those may differ for a village.
const UNEVEN: i64 = 10;
/// The biome with no village, by its name.
const NO_VILLAGE_IN: &str = "sandbox:mountains";

/// The blocks from a point a road may take to the next, and the points on a side
/// of a cell. They are in the middle of their 8×8 blocks, so that the outermost
/// ones a road may take, one from the border, are as far from it on every side.
const STEP: i64 = 8;
const POINTS: usize = (CELL / STEP) as usize;
/// What a road costs: a step along x or z, a diagonal one (√2 times that), and
/// the square of the climb in blocks times [`CLIMB`]. No road costs more than
/// [`MOST_COST`], 512 straight steps.
const STRAIGHT: u64 = 100;
const DIAGONAL: u64 = 141;
const CLIMB: u64 = 60;
const MOST_COST: u64 = 51_200;
/// The times a road's points are drawn towards their neighbours, sideways and
/// then in height.
const SIDEWAYS_PASSES: usize = 3;
const HEIGHT_PASSES: usize = 8;

/// The radius of the clearing, which is flat, and the width of its edge, in
/// which the village's height turns into that of the land.
const CLEARING: f64 = 24.0;
const EDGE: f64 = 16.0;
/// Half the width of a road, and how far from its middle it has come down or up
/// to the land.
const ROAD: f64 = 2.5;
const ROAD_REACH: f64 = ROAD + 4.0;

/// Where the middles of huts may be, from the village's: eight places evenly
/// around it, 14 from it or the nearest whole blocks to that. With
/// [`HUT_HALF`] no two touch, and all are on the clearing.
const HUT_PLACES: [[i64; 2]; 8] = [
    [14, 0],
    [10, 10],
    [0, 14],
    [-10, 10],
    [-14, 0],
    [-10, -10],
    [0, -14],
    [10, -10],
];
/// The fewest and the most huts of a village.
const HUTS: (usize, usize) = (4, 6);
/// The blocks from a hut's middle to its walls, which are 7 long.
const HUT_HALF: i64 = 3;
/// The height of the walls, over the floor at the height of the clearing, and of
/// the doorway in one of them. The roof is over the walls.
const WALL: i64 = 4;
const DOORWAY: i64 = 3;
/// The blocks from the village's middle to the farthest wall, along x or z.
const HUTS_REACH: i64 = 14 + HUT_HALF;

/// The regions a copy keeps: as many as the largest view distance, 16 chunks,
/// reaches, which is 4 along each axis. One is a few KB.
const KEPT: usize = 16;

/// The stage, for [`Setup::stage`](hive_api::Setup::stage). Its value is the
/// slider's, above 0 and at most 1: at 0 the game does not list the stage.
pub(super) fn declaration() -> StageDef {
    StageDef {
        name: "sandbox:villages".to_owned(),
        version: VERSION,
        values: vec!["amount".to_owned()],
        map: Some(CELL_CHUNKS),
        ground: Some(LIMIT),
    }
}

/// The numbers drawn for the cell at `cell`, for what is called `name`.
fn draws(seed: u64, name: &str, cell: [i64; 2]) -> impl Iterator<Item = u64> {
    let [x, z] = cell.map(|at| at as u64);
    let of_cell = mix(mix(named_seed(seed, name) ^ x) ^ z);
    (0..).map(move |index| mix(of_cell.wrapping_add(index)))
}

/// A number from 0 to below `end`, which is at most 2^32, from a drawn one.
fn below(draw: u64, end: u64) -> u64 {
    ((draw >> 32) * end) >> 32
}

/// A village, its place counted from the first block column of its cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Village {
    x: i64,
    z: i64,
    /// The height of the clearing.
    height: i64,
}

/// A place on a road, counted as a [`Village`]'s. All are exact, so that the two
/// cells of a road have the same one: the passes that smooth it leave x and z of
/// 64ths of a block and a height, which fits an `i32`, of 65 536ths.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Point {
    x: f64,
    z: f64,
    height: f64,
}

/// What a region of the map holds: the cell's village, if it has one, and the
/// roads that leave it.
#[derive(Clone, Debug, Default, PartialEq)]
struct Plan {
    village: Option<Village>,
    roads: Vec<Vec<Point>>,
}

impl Plan {
    /// The region's bytes: none without a village, and else its x and z (`u16`)
    /// and its height (`i32`), and for each road the number of its points
    /// (`u16`) and the three `f64` of each. All little-endian.
    fn bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let Some(village) = self.village else {
            return out;
        };
        // Within a cell, and a ground's height fits an `i32`.
        out.extend_from_slice(&(village.x as u16).to_le_bytes());
        out.extend_from_slice(&(village.z as u16).to_le_bytes());
        out.extend_from_slice(&(village.height as i32).to_le_bytes());
        for road in &self.roads {
            // A way has fewer points than two cells, 8192.
            out.extend_from_slice(&(road.len() as u16).to_le_bytes());
            for point in road {
                for number in [point.x, point.z, point.height] {
                    out.extend_from_slice(&number.to_le_bytes());
                }
            }
        }
        out
    }

    /// What [`bytes`](Self::bytes) gave; a road that is not whole is left out.
    fn from_bytes(mut bytes: &[u8]) -> Self {
        /// The next `N` bytes, if there are so many.
        fn take<const N: usize>(bytes: &mut &[u8]) -> Option<[u8; N]> {
            let (first, rest) = bytes.split_first_chunk()?;
            *bytes = rest;
            Some(*first)
        }
        fn village(bytes: &mut &[u8]) -> Option<Village> {
            Some(Village {
                x: u16::from_le_bytes(take(bytes)?).into(),
                z: u16::from_le_bytes(take(bytes)?).into(),
                height: i32::from_le_bytes(take(bytes)?).into(),
            })
        }
        fn road(bytes: &mut &[u8]) -> Option<Vec<Point>> {
            let points = u16::from_le_bytes(take(bytes)?);
            (0..points)
                .map(|_| {
                    Some(Point {
                        x: f64::from_le_bytes(take(bytes)?),
                        z: f64::from_le_bytes(take(bytes)?),
                        height: f64::from_le_bytes(take(bytes)?),
                    })
                })
                .collect()
        }
        let village = village(&mut bytes);
        let roads = std::iter::from_fn(|| road(&mut bytes)).collect();
        Self { village, roads }
    }

    /// The pieces of the roads that come near the chunk column whose first block
    /// column is `(x, z)`, each with the number of its road.
    fn near(&self, x: i64, z: i64) -> Vec<(usize, [Point; 2])> {
        // Small numbers: within a cell.
        let first = [x as f64, z as f64];
        let meets = |a: f64, b: f64, first: f64| {
            a.min(b) < first + CHUNK as f64 + ROAD_REACH && a.max(b) > first - ROAD_REACH
        };
        self.roads
            .iter()
            .enumerate()
            .flat_map(|(road, points)| points.array_windows().map(move |&piece| (road, piece)))
            .filter(|(_, [a, b])| meets(a.x, b.x, first[0]) && meets(a.z, b.z, first[1]))
            .collect()
    }

    /// Whether the clearing or its edge comes near that chunk column.
    fn clears(&self, x: i64, z: i64) -> bool {
        let reach = (CLEARING + EDGE) as i64;
        self.village.is_some_and(|village| {
            (x - reach..=x + CHUNK + reach).contains(&village.x)
                && (z - reach..=z + CHUNK + reach).contains(&village.z)
        })
    }

    /// What the village and `near`, the pieces of road about, make of the block
    /// column `(x, z)`: its height, and whether it is paved. `given` is the
    /// height of its ground, asked for only where it counts.
    fn column(
        &self,
        near: &[(usize, [Point; 2])],
        (x, z): (i64, i64),
        given: impl FnOnce() -> i64,
    ) -> Option<(i64, bool)> {
        let (px, pz) = (x as f64, z as f64);
        // How much of the edge is left, and the height it comes down from.
        let mut edge = None;
        if let Some(village) = self.village {
            let (dx, dz) = (px - village.x as f64, pz - village.z as f64);
            let away = (dx * dx + dz * dz).sqrt();
            if away <= CLEARING {
                return Some((village.height, true));
            }
            let left = (CLEARING + EDGE - away) / EDGE;
            edge = (left > 0.0).then_some((left, village.height as f64));
        }
        // The square of the way to the nearest place of each road that reaches
        // the column, and the height there. No cell has more than four.
        let mut roads = [None::<(f64, f64)>; 4];
        for (road, [a, b]) in near {
            let (away, height) = nearest(*a, *b, px, pz);
            if away < ROAD_REACH * ROAD_REACH
                && let Some(road) = roads.get_mut(*road)
                && road.is_none_or(|(nearer, _)| away < nearer)
            {
                *road = Some((away, height));
            }
        }
        if edge.is_none() && roads.iter().all(Option::is_none) {
            return None;
        }
        let given = given() as f64;
        // `part` of the way from the land to `height`.
        let from_given = |height: f64, part: f64| given + (height - given) * part;
        let (mut paved, mut left, mut sum) = (false, 0.0, 0.0);
        for (away, height) in roads.into_iter().flatten() {
            let away = away.sqrt();
            paved |= away <= ROAD;
            let part = ((ROAD_REACH - away) / (ROAD_REACH - ROAD)).min(1.0);
            let weight = (ROAD_REACH - away) / ROAD_REACH;
            left += weight;
            sum += weight * from_given(height, part);
        }
        // A road goes through the edge of a clearing as it is.
        if !paved && let Some((weight, height)) = edge {
            left += weight;
            sum += weight * from_given(height, weight);
        }
        // `left` is above 0: one of them reaches the column.
        Some(((sum / left + 0.5).floor() as i64, paved))
    }
}

/// The square of the way from `(x, z)` to the nearest place between `a` and `b`,
/// and the height there.
fn nearest(a: Point, b: Point, x: f64, z: f64) -> (f64, f64) {
    let (along_x, along_z) = (b.x - a.x, b.z - a.z);
    let length = along_x * along_x + along_z * along_z;
    let part = if length > 0.0 {
        (((x - a.x) * along_x + (z - a.z) * along_z) / length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (dx, dz) = (x - a.x - along_x * part, z - a.z - along_z * part);
    (dx * dx + dz * dz, a.height + (b.height - a.height) * part)
}

/// A hut, its middle counted as a [`Village`]'s place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Hut {
    x: i64,
    z: i64,
    /// The way from its middle to its doorway, one block along x or z.
    door: [i64; 2],
    /// Whether its walls are of brick and its roof of wood, or the other way
    /// round.
    brick: bool,
}

impl Hut {
    /// Its block `(dx, dz)` from its middle and `up` over the clearing; `None`
    /// for what is inside, the doorway and beyond it.
    fn block(&self, [dx, up, dz]: [i64; 3], blocks: Blocks) -> Option<BlockId> {
        let out = dx.abs().max(dz.abs());
        let (walls, roof) = if self.brick {
            (blocks.brick, blocks.wood)
        } else {
            (blocks.wood, blocks.brick)
        };
        let door = [dx, dz] == self.door.map(|way| way * HUT_HALF);
        match up {
            _ if out > HUT_HALF => None,
            0 => Some(blocks.stone),
            1..=WALL if out == HUT_HALF && !(door && up <= DOORWAY) => Some(walls),
            _ if up == WALL + 1 => Some(roof),
            _ => None,
        }
    }
}

/// The huts of `village`, of the cell at `cell`.
fn huts(seed: u64, cell: [i64; 2], village: Village) -> Vec<Hut> {
    let mut draws = draws(seed, "huts", cell);
    let mut draw = |end: usize| below(draws.next().unwrap_or_default(), end as u64) as usize;
    let (fewest, most) = HUTS;
    let count = fewest + draw(most - fewest + 1);
    let mut places = HUT_PLACES;
    (0..count)
        .map(|taken| {
            places.swap(taken, taken + draw(HUT_PLACES.len() - taken));
            let [x, z] = places[taken];
            // Towards the middle; of the two walls that face it in a hut at a
            // corner, one or the other.
            let along_x = z == 0 || x != 0 && draw(2) == 0;
            Hut {
                x: village.x + x,
                z: village.z + z,
                door: if along_x {
                    [-x.signum(), 0]
                } else {
                    [0, -z.signum()]
                },
                brick: draw(2) == 0,
            }
        })
        .collect()
}

/// A region as a copy keeps it.
#[derive(Debug)]
struct Cell {
    /// Its place, in regions.
    place: [i64; 2],
    plan: Plan,
    huts: Vec<Hut>,
}

/// What the villages depend on in the world they are made for.
#[derive(Debug)]
struct Country {
    seed: u64,
    /// The chance that a cell that could have a village has one.
    amount: f64,
    no_village_in: Option<BiomeId>,
    /// The regions read last, the oldest first: at most [`KEPT`].
    kept: VecDeque<Cell>,
}

impl Country {
    /// The region that the chunk column `(cx, cz)` is in, and the column's first
    /// block column, counted from the region's. `read` gives the region's bytes,
    /// and is asked only if it is not kept.
    fn cell(
        &mut self,
        [cx, cz]: [i64; 2],
        read: impl FnOnce() -> Option<Vec<u8>>,
    ) -> Option<(&Cell, [i64; 2])> {
        let side = i64::from(CELL_CHUNKS);
        let place = [cx, cz].map(|at| at.div_euclid(side));
        let first = [cx, cz].map(|at| at.rem_euclid(side) * CHUNK);
        // From the newest: most chunks are in the region of the last one.
        if let Some(at) = self.kept.iter().rposition(|cell| cell.place == place) {
            return Some((&self.kept[at], first));
        }
        let plan = Plan::from_bytes(&read()?);
        let huts = plan
            .village
            .map_or_else(Vec::new, |village| huts(self.seed, place, village));
        if self.kept.len() == KEPT {
            self.kept.pop_front();
        }
        self.kept.push_back(Cell { place, plan, huts });
        Some((self.kept.back()?, first))
    }
}

/// The first block column of the cell at `cell`; `None` if the cell is beyond
/// the world's ends.
fn origin(cell: [i64; 2]) -> Option<[i64; 2]> {
    let first = |at: i64| {
        let first = at.checked_mul(CELL)?;
        first.checked_add(CELL - 1).map(|_| first)
    };
    Some([first(cell[0])?, first(cell[1])?])
}

/// A region being planned: the land is asked for where it is needed alone.
struct Planner<'a> {
    region: &'a MapRegion<'a>,
    country: &'a Country,
}

impl Planner<'_> {
    /// The village of the cell at `cell`, which may be another than the
    /// region's.
    fn village(&self, cell: [i64; 2]) -> Option<Village> {
        let first = origin(cell)?;
        let mut draws = draws(self.country.seed, "village", cell);
        // The 53 bits that an `f64` holds: from 0 to just below 1.
        let chance = (draws.next()? >> 11) as f64 / (1_u64 << 53) as f64;
        if chance >= self.country.amount {
            return None;
        }
        let mut best: Option<(i64, Village)> = None;
        for _ in 0..TRIES {
            let mut draw =
                || Some(BORDER + below(draws.next()?, (CELL - 2 * BORDER) as u64) as i64);
            let (x, z) = (draw()?, draw()?);
            let half = i64::from(SURVEY / 2 * SURVEY_STEP);
            let grounds = self.region.grounds(&Grid {
                x: first[0] + x - half,
                z: first[1] + z - half,
                step: SURVEY_STEP,
                columns: SURVEY,
                rows: SURVEY,
            })?;
            let middle = grounds.get(grounds.len() / 2)?;
            if middle.biome.is_some() && middle.biome == self.country.no_village_in
                || grounds.iter().any(|ground| ground.water.is_some())
            {
                continue;
            }
            let heights = grounds.iter().map(|ground| ground.height);
            let uneven = heights.clone().max()? - heights.clone().min()?;
            // The first of the flattest.
            if uneven <= UNEVEN && best.is_none_or(|(flattest, _)| uneven < flattest) {
                let count = grounds.len() as i64;
                // The nearest to the mean.
                let height = (2 * heights.sum::<i64>() + count).div_euclid(2 * count);
                best = Some((uneven, Village { x, z, height }));
            }
        }
        best.map(|(_, village)| village)
    }

    /// The heights of the points of the cell at `cell`, x fastest, then z; `None`
    /// for one under water. Without a land there is none of it.
    fn points(&self, cell: [i64; 2]) -> Option<Vec<Option<i64>>> {
        let [x, z] = origin(cell)?;
        let grounds = self.region.grounds(&Grid {
            x: x + STEP / 2,
            z: z + STEP / 2,
            step: STEP as u32,
            // All that one call of the engine gives.
            columns: POINTS as u32,
            rows: POINTS as u32,
        })?;
        let height = |ground: &hive_api::Ground| ground.water.is_none().then_some(ground.height);
        Some(grounds.iter().map(height).collect())
    }

    /// What the region holds.
    fn plan(&self) -> Plan {
        let here = self.region.position();
        let Some(village) = self.village(here) else {
            return Plan::default();
        };
        let mut own_points = None;
        let mut roads = Vec::new();
        for [dx, dz] in [[1, 0], [0, 1], [-1, 0], [0, -1]] {
            let Some(beside) = here[0].checked_add(dx).zip(here[1].checked_add(dz)) else {
                continue;
            };
            let beside = [beside.0, beside.1];
            let Some(other) = self.village(beside) else {
                continue;
            };
            if own_points.is_none() {
                own_points = self.points(here);
            }
            let (Some(own), Some(others)) = (&own_points, self.points(beside)) else {
                continue;
            };
            let south = dz != 0;
            // From the western or the northern cell, whichever this one is.
            if dx + dz > 0 {
                roads.extend(road([(village, own), (other, &others)], south));
            } else if let Some(mut road) = road([(other, &others), (village, own)], south) {
                // Counted from that cell, so moved to count from this one.
                for point in &mut road {
                    point.x += (dx * CELL) as f64;
                    point.z += (dz * CELL) as f64;
                }
                roads.push(road);
            }
        }
        Plan {
            village: Some(village),
            roads,
        }
    }
}

/// The road from the village of a cell to that of the one east of it, or `south`
/// of it, each with the heights of its cell's points. It is counted from the
/// first cell. `None` if the way is closed, too long or too steep.
fn road(
    [(from, from_points), (to, to_points)]: [(Village, &Vec<Option<i64>>); 2],
    south: bool,
) -> Option<Vec<Point>> {
    let points: Vec<Option<i64>> = if south {
        from_points.iter().chain(to_points).copied().collect()
    } else {
        let rows = from_points.chunks(POINTS).zip(to_points.chunks(POINTS));
        rows.flat_map(|(west, east)| west.iter().chain(east))
            .copied()
            .collect()
    };
    let columns = if south { POINTS } else { 2 * POINTS };
    let (dx, dz) = if south { (0, CELL) } else { (CELL, 0) };
    let to = Village {
        x: to.x + dx,
        z: to.z + dz,
        ..to
    };
    // The point whose 8×8 blocks the village's middle is in: no other is nearer.
    let point_of =
        |village: Village| (village.z / STEP) as usize * columns + (village.x / STEP) as usize;
    let way = cheapest(&points, columns, point_of(from), point_of(to))?;

    // Exact in an `f64`: whole numbers, and each pass divides by 4.
    let place = |index: usize| {
        let at = |index: usize| (index as i64 * STEP + STEP / 2) as f64;
        [at(index % columns), at(index / columns)]
    };
    let mut places: Vec<[f64; 2]> = way.iter().map(|&index| place(index)).collect();
    let mut heights: Vec<f64> = way
        .iter()
        .map(|&index| points[index].unwrap_or_default() as f64)
        .collect();
    for _ in 0..SIDEWAYS_PASSES {
        let before = places.clone();
        for (at, [a, b, c]) in before.array_windows().enumerate() {
            places[at + 1] = [0, 1].map(|axis| (a[axis] + 2.0 * b[axis] + c[axis]) / 4.0);
        }
    }
    // What is on a clearing has its height, the first and the last point always.
    let mut fixed = vec![false; places.len()];
    for ((place, height), fixed) in places.iter().zip(&mut heights).zip(&mut fixed) {
        for village in [from, to] {
            let (dx, dz) = (place[0] - village.x as f64, place[1] - village.z as f64);
            if dx * dx + dz * dz <= CLEARING * CLEARING {
                (*height, *fixed) = (village.height as f64, true);
            }
        }
    }
    for _ in 0..HEIGHT_PASSES {
        let before = heights.clone();
        for (at, [a, b, c]) in before.array_windows().enumerate() {
            if !fixed[at + 1] {
                heights[at + 1] = (a + 2.0 * b + c) / 4.0;
            }
        }
    }
    let steep = places.array_windows().zip(heights.array_windows()).any(
        |([[ax, az], [bx, bz]], [a, b])| {
            let (dx, dz, climb) = (bx - ax, bz - az, b - a);
            climb * climb > dx * dx + dz * dz
        },
    );
    (!steep).then(|| {
        let point = |(&[x, z], &height): (&[f64; 2], &f64)| Point { x, z, height };
        places.iter().zip(&heights).map(point).collect()
    })
}

/// The cheapest way from one of `points` to another, by their indices, the two
/// included: A*, whose ties go to the lower index. `columns` of them make a row,
/// `None` is closed, and so are the outermost ones.
fn cheapest(points: &[Option<i64>], columns: usize, from: usize, to: usize) -> Option<Vec<usize>> {
    let rows = points.len() / columns;
    let at = |index: usize| (index % columns, index / columns);
    let goal = at(to);
    // The least that is left: as if all were open and level.
    let left = |index: usize| {
        let (x, z) = at(index);
        let (dx, dz) = (x.abs_diff(goal.0) as u64, z.abs_diff(goal.1) as u64);
        STRAIGHT * (dx.max(dz) - dx.min(dz)) + DIAGONAL * dx.min(dz)
    };
    let mut costs = vec![u64::MAX; points.len()];
    let mut came = vec![from; points.len()];
    let mut open = BinaryHeap::from([Reverse((left(from), from))]);
    costs[from] = 0;
    while let Some(Reverse((least, index))) = open.pop() {
        if least > MOST_COST {
            return None;
        }
        if index == to {
            let mut way = vec![to];
            while let Some(&last) = way.last()
                && last != from
            {
                way.push(came[last]);
            }
            way.reverse();
            return Some(way);
        }
        // Found again for less since it was put there.
        if least > costs[index] + left(index) {
            continue;
        }
        let height = points[index]?;
        let (x, z) = at(index);
        for (next_z, next_x) in (z - 1..=z + 1).flat_map(|z| (x - 1..=x + 1).map(move |x| (z, x))) {
            if next_x == 0 || next_z == 0 || next_x == columns - 1 || next_z == rows - 1 {
                continue;
            }
            let next = next_z * columns + next_x;
            let Some(next_height) = points[next] else {
                continue;
            };
            let step = if next_x != x && next_z != z {
                DIAGONAL
            } else {
                STRAIGHT
            };
            // Saturating, for a land no engine makes.
            let climb = height.abs_diff(next_height);
            let cost = CLIMB
                .saturating_mul(climb.saturating_mul(climb))
                .saturating_add(costs[index] + step);
            if cost < costs[next] {
                costs[next] = cost;
                came[next] = index;
                open.push(Reverse((cost.saturating_add(left(next)), next)));
            }
        }
    }
    None
}

/// The code of the stage.
#[derive(Debug)]
pub(super) struct Villages {
    /// The stage it is the code of.
    pub(super) id: StageId,
    blocks: Blocks,
    /// That of the world this copy was started for.
    country: Option<Country>,
}

impl Villages {
    /// The code of the stage `id` over `blocks`, not yet started.
    pub(super) fn new(id: StageId, blocks: Blocks) -> Self {
        Self {
            id,
            blocks,
            country: None,
        }
    }

    /// [`Stages::copy`](hive_api::Stages::copy).
    pub(super) fn copy(&self) -> Self {
        Self::new(self.id, self.blocks)
    }

    /// [`Stages::start`](hive_api::Stages::start).
    pub(super) fn start(&mut self, world: &StageWorld) {
        let stage = world.stages.iter().find(|stage| stage.stage == self.id);
        self.country = stage.map(|stage| Country {
            seed: stage.seed,
            amount: stage.values.first().copied().unwrap_or(0.0).into(),
            no_village_in: world
                .biomes
                .iter()
                .position(|biome| biome == NO_VILLAGE_IN)
                // A world has at most 256.
                .map(|index| BiomeId::new(index as u16)),
            kept: VecDeque::new(),
        });
    }

    /// [`Stages::map`](hive_api::Stages::map): the cell's village and roads.
    pub(super) fn map(&self, region: &MapRegion<'_>) -> Vec<u8> {
        let Some(country) = &self.country else {
            return Vec::new();
        };
        Planner { region, country }.plan().bytes()
    }

    /// [`Stages::shape`](hive_api::Stages::shape): the clearing and the roads.
    pub(super) fn shape(&mut self, column: &mut ShapeColumn<'_>) {
        let Some(country) = &mut self.country else {
            return;
        };
        let Some((cell, [x, z])) = country.cell(column.position(), || column.map(0, 0)) else {
            return;
        };
        let near = cell.plan.near(x, z);
        if near.is_empty() && !cell.plan.clears(x, z) {
            return;
        }
        for (dx, dz) in (0..SIDE).flat_map(|dz| (0..SIDE).map(move |dx| (dx, dz))) {
            let at = (x + i64::from(dx), z + i64::from(dz));
            let given = || column.given(dx, dz).height;
            if let Some((height, paved)) = cell.plan.column(&near, at, given) {
                column.set(dx, dz, height, paved.then_some(self.blocks.dirt));
            }
        }
    }

    /// [`Stages::run`](hive_api::Stages::run): the huts.
    pub(super) fn run(&mut self, chunk: &mut StageChunk<'_>) {
        let Some(country) = &mut self.country else {
            return;
        };
        let at = chunk.position();
        let Some((cell, [x, z])) = country.cell([at.x(), at.z()], || chunk.map(0, 0)) else {
            return;
        };
        let Some(village) = cell.plan.village else {
            return;
        };
        let reaches = |middle: i64, first: i64| {
            first <= middle + HUTS_REACH && middle - HUTS_REACH < first + CHUNK
        };
        let y = at.y() * CHUNK;
        if !(reaches(village.x, x) && reaches(village.z, z))
            || y > village.height + WALL + 1
            || y + CHUNK <= village.height
        {
            return;
        }
        for hut in &cell.huts {
            let within = |middle: i64, first: i64| {
                (middle - HUT_HALF).max(first)..=(middle + HUT_HALF).min(first + CHUNK - 1)
            };
            let heights = village.height.max(y)..=(village.height + WALL + 1).min(y + CHUNK - 1);
            for at_y in heights {
                for at_z in within(hut.z, z) {
                    for at_x in within(hut.x, x) {
                        let from_middle = [at_x - hut.x, at_y - village.height, at_z - hut.z];
                        // Within the chunk, by the ranges.
                        let local =
                            LocalPos::new((at_x - x) as u8, (at_y - y) as u8, (at_z - z) as u8);
                        if let Some(local) = local
                            && let Some(block) = hut.block(from_middle, self.blocks)
                        {
                            chunk.set(local, block);
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::{Arc, Mutex};

    use hive::math::{Vec2, Vec3};
    use hive::{Button, Game, Runner, TickRate, WorldPos};
    use hive_api::{
        ChunkPos, Frame, Ground, MapHost, PresentInput, Setup, SetupError, StageStart, Stages,
        TickInput, World,
    };

    use super::*;
    use crate::player::Body;
    use crate::terrain::tests::id_of;
    use crate::{Mode, Opening, Sandbox, WorldKind, create, options, terrain};

    /// The cells of the village nearest to the landing and of the next one, to
    /// the south of it, in the default world.
    const FIRST: [i64; 2] = [1, 0];
    const NEXT: [i64; 2] = [1, 1];

    /// The cells looked at where many are: 64 around the origin.
    const CELLS: std::ops::Range<i64> = -4..4;

    /// The stage's seed in the sandbox's default world, whose seed is 7.
    fn stage_seed() -> u64 {
        named_seed(7, "sandbox:villages")
    }

    /// What is asked of a chunk in the hands of the villages.
    type Question = Box<dyn FnOnce(&StageChunk<'_>) + Send>;
    /// One that is asked once, by whichever copy comes first.
    type Once = Arc<Mutex<Option<Question>>>;

    /// The sandbox, whose stage of the villages answers a question in the first
    /// chunk it is run on: of its map and of the shaped ground, anywhere.
    struct Asking(Sandbox, Once);

    struct AskingStages(Box<dyn Stages>, Once);

    impl Stages for AskingStages {
        fn copy(&self) -> Box<dyn Stages> {
            Box::new(Self(self.0.copy(), Arc::clone(&self.1)))
        }

        fn start(&mut self, world: &StageWorld) {
            self.0.start(world);
        }

        fn run(&mut self, stage: StageId, chunk: &mut StageChunk<'_>) {
            self.0.run(stage, chunk);
            // The villages, which are declared after the islands.
            if stage == StageId::new(1)
                && let Some(question) = self.1.lock().unwrap().take()
            {
                question(chunk);
            }
        }

        fn map(&mut self, stage: StageId, region: &MapRegion<'_>) -> Vec<u8> {
            self.0.map(stage, region)
        }

        fn shape(&mut self, stage: StageId, column: &mut ShapeColumn<'_>) {
            self.0.shape(stage, column);
        }
    }

    impl Game for Asking {
        fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
            self.0.init(setup)
        }

        fn stages(&self) -> Option<Box<dyn Stages>> {
            let stages = self.0.stages()?;
            Some(Box::new(AskingStages(stages, Arc::clone(&self.1))))
        }

        fn tick(&mut self, input: &TickInput, world: &mut World) {
            self.0.tick(input, world);
        }

        fn present(&self, input: &PresentInput, frame: &mut Frame) {
            self.0.present(input, frame);
        }
    }

    /// The default world of biomes at `distance` chunks around `(x, y, z)`, with
    /// the slider at `amount`, all loaded.
    fn loaded([x, y, z]: [i64; 3], distance: &str, amount: f32) -> Runner<Sandbox> {
        let asked = options(WorldKind::Biomes, Opening::View)
            .with("view_distance", distance)
            .with("view", &format!("{x},{y},{z},0,0"));
        let mut r = Runner::new(create(&asked), TickRate::DEFAULT).unwrap();
        r.input_param(id_of(&r, "sandbox:villages"), amount);
        r.step();
        r.finish_loading();
        r
    }

    /// What `question` says in the default world.
    fn asked<T: Send + 'static>(question: impl FnOnce(&StageChunk<'_>) -> T + Send + 'static) -> T {
        let answer = Arc::new(Mutex::new(None));
        let given = Arc::clone(&answer);
        let question: Question = Box::new(move |chunk| {
            *given.lock().unwrap() = Some(question(chunk));
        });
        let game = create(&options(WorldKind::Biomes, Opening::View).with("view_distance", "4"));
        let game = Asking(game, Arc::new(Mutex::new(Some(question))));
        let mut r = Runner::new(game, TickRate::DEFAULT).unwrap();
        r.step();
        r.finish_loading();
        let answer = answer.lock().unwrap().take();
        answer.expect("the stage ran on a chunk")
    }

    /// The plan of the cell at `cell`, asked for from `chunk`.
    fn plan_of(chunk: &StageChunk<'_>, cell: [i64; 2]) -> Plan {
        let at = chunk.position();
        let side = i64::from(CELL_CHUNKS);
        let [dx, dz] = [
            cell[0] - at.x().div_euclid(side),
            cell[1] - at.z().div_euclid(side),
        ];
        Plan::from_bytes(&chunk.map(dx as i32, dz as i32).expect("in the world"))
    }

    /// The height, by x and z, of every block column in `cells` whose top is of
    /// dirt, which no biome has: the clearings and the roads, as the engine tells
    /// its shaped ground. Water over one is reported as `None`.
    fn dirt(
        chunk: &StageChunk<'_>,
        dirt: BlockId,
        cells: impl Iterator<Item = [i64; 2]>,
    ) -> BTreeMap<[i64; 2], Option<i64>> {
        let side = i64::from(CELL_CHUNKS);
        let mut found = BTreeMap::new();
        for cell in cells {
            let plan = plan_of(chunk, cell);
            for (cx, cz) in (0..side).flat_map(|cz| (0..side).map(move |cx| (cx, cz))) {
                let (x, z) = (cx * CHUNK, cz * CHUNK);
                if plan.near(x, z).is_empty() && !plan.clears(x, z) {
                    continue;
                }
                let (cx, cz) = (cell[0] * side + cx, cell[1] * side + cz);
                let ground = chunk.chunk_ground(cx, cz).expect("a land");
                for (x, z) in (0..SIDE).flat_map(|z| (0..SIDE).map(move |x| (x, z))) {
                    let Ground {
                        height,
                        water,
                        surface,
                        ..
                    } = ground.at(x, z);
                    if surface == dirt {
                        let at = [cx * CHUNK + i64::from(x), cz * CHUNK + i64::from(z)];
                        found.insert(at, water.is_none().then_some(height));
                    }
                }
            }
        }
        found
    }

    /// The game's blocks.
    fn blocks() -> Blocks {
        let mut game = Sandbox::new(WorldKind::Biomes);
        game.init(&mut Setup::new(TickRate::DEFAULT)).unwrap();
        game.blocks.unwrap()
    }

    fn cells() -> impl Iterator<Item = [i64; 2]> {
        CELLS.flat_map(|z| CELLS.map(move |x| [x, z]))
    }

    /// Each road between two of 64 cells is in the region of both, the same to
    /// the last bit, and no region has one that its neighbour does not know.
    #[test]
    fn the_two_cells_of_a_road_find_the_same_one() {
        let plans: BTreeMap<_, _> =
            asked(|chunk| cells().map(|cell| (cell, plan_of(chunk, cell))).collect());
        // The roads of a cell that cross into the one beside it at `side`, as
        // counted from the cell `by` cells back.
        let towards = |cell: [i64; 2], side: [i64; 2], by: [i64; 2]| -> Vec<Vec<Point>> {
            let crosses = |point: &Point| {
                let along = side[0] as f64 * point.x + side[1] as f64 * point.z;
                along
                    > if side[0] + side[1] > 0 {
                        CELL as f64
                    } else {
                        0.0
                    }
            };
            let moved = |point: &Point| Point {
                x: point.x + (by[0] * CELL) as f64,
                z: point.z + (by[1] * CELL) as f64,
                ..*point
            };
            let roads = plans[&cell].roads.iter();
            roads
                .filter(|road| road.iter().any(crosses))
                .map(|road| road.iter().map(moved).collect())
                .collect()
        };
        let (mut joined, mut apart) = (0, 0);
        for [x, z] in cells() {
            for [dx, dz] in [[1, 0], [0, 1]] {
                let beside = [x + dx, z + dz];
                if !plans.contains_key(&beside) {
                    continue;
                }
                let there = towards([x, z], [dx, dz], [0, 0]);
                let back = towards(beside, [-dx, -dz], [dx, dz]);
                assert_eq!(there, back, "between {x}, {z} and {beside:?}");
                assert!(there.len() <= 1);
                joined += there.len();
                apart += usize::from(there.is_empty());
            }
        }
        // Both kinds are there to compare.
        assert!(joined > 20 && apart > 5, "{joined} roads, {apart} without");
    }

    /// Over the ground the engine tells in 64 cells, where roads join and cross
    /// too: no dirt is under water, and of the pairs of neighbouring columns of
    /// dirt at most 1 in 10 000 differ by more than the block a player can jump.
    #[test]
    fn roads_are_dry_and_can_be_walked() {
        let block = blocks().dirt;
        let dirt = asked(move |chunk| dirt(chunk, block, cells()));
        let (mut pairs, mut high) = (0, Vec::new());
        for (&[x, z], height) in &dirt {
            let height = height.unwrap_or_else(|| panic!("{x}, {z} is under water"));
            for beside in [[x + 1, z], [x, z + 1]] {
                if let Some(&Some(other)) = dirt.get(&beside) {
                    pairs += 1;
                    if height.abs_diff(other) > 1 {
                        high.push([x, z]);
                    }
                }
            }
        }
        assert!(pairs > 100_000, "only {pairs} pairs");
        assert!(
            high.len() * 10_000 <= pairs,
            "{} of {pairs} pairs: {high:?}",
            high.len()
        );
    }

    /// A land made for a test, the same in every block column; `None` for a world
    /// without one.
    struct Flat(Option<Ground>);

    impl MapHost for Flat {
        fn grounds(&self, grid: &Grid) -> Option<Vec<Ground>> {
            grid.positions().map(|_| self.0).collect()
        }
    }

    impl Flat {
        fn at(height: i64) -> Self {
            Self(Some(Ground {
                height,
                biome: Some(BiomeId::new(0)),
                water: None,
                surface: BlockId::new(1),
            }))
        }

        /// [`plan_over`] this land.
        fn plan(&self, cell: [i64; 2], amount: f32) -> Plan {
            plan_over(self, cell, amount)
        }
    }

    /// A dry land that climbs to the east, by exactly this many blocks over the
    /// 48 that a survey spans.
    struct Slope(i64);

    impl MapHost for Slope {
        fn grounds(&self, grid: &Grid) -> Option<Vec<Ground>> {
            let span = i64::from((SURVEY - 1) * SURVEY_STEP);
            grid.positions()
                .map(|[x, _]| Flat::at((x * self.0).div_euclid(span)).0)
                .collect()
        }
    }

    /// The region of `cell` over `land`, with the slider at `amount`, in a world
    /// whose second biome is the mountains.
    fn plan_over(land: &dyn MapHost, cell: [i64; 2], amount: f32) -> Plan {
        let mut code = Villages::new(StageId::new(3), blocks());
        code.start(&StageWorld {
            seed: 7,
            biomes: vec!["sandbox:plains".to_owned(), NO_VILLAGE_IN.to_owned()],
            stages: vec![StageStart {
                stage: StageId::new(3),
                seed: stage_seed(),
                values: vec![amount],
            }],
        });
        Plan::from_bytes(&code.map(&MapRegion::new(land, cell, CELL_CHUNKS)))
    }

    /// On flat land a cell has a village whatever the height, four level roads,
    /// and a place at least 96 blocks from its border. It has none under water, in
    /// the mountains, or without a land.
    #[test]
    fn flat_dry_land_has_a_village_at_any_height() {
        for height in [
            i64::from(i32::MIN),
            -100_001,
            -3,
            0,
            62,
            i64::from(i32::MAX),
        ] {
            let plan = Flat::at(height).plan([-3, 5], 1.0);
            let village = plan.village.expect("a village");
            assert_eq!(village.height, height);
            let inside = BORDER..CELL - BORDER;
            assert!(inside.contains(&village.x) && inside.contains(&village.z));
            assert_eq!(plan.roads.len(), 4, "at {height}");
            for point in plan.roads.iter().flatten() {
                assert_eq!(point.height.to_bits(), (height as f64).to_bits());
            }
            // What they make of a column is at that height too.
            let (x, z) = (village.x, village.z);
            let near = plan.near(x.div_euclid(CHUNK) * CHUNK, z.div_euclid(CHUNK) * CHUNK);
            assert_eq!(plan.column(&near, (x, z), || 0), Some((height, true)));
            let middle = plan.roads[0][plan.roads[0].len() / 2];
            let (x, z) = (middle.x as i64, middle.z as i64);
            let near = plan.near(x.div_euclid(CHUNK) * CHUNK, z.div_euclid(CHUNK) * CHUNK);
            assert_eq!(plan.column(&near, (x, z), || height), Some((height, true)));
        }

        let Flat(land) = Flat::at(50);
        let water = land.map(|land| Ground {
            water: Some(62),
            ..land
        });
        assert_eq!(Flat(water).plan([-3, 5], 1.0), Plan::default());
        let mountains = land.map(|land| Ground {
            biome: Some(BiomeId::new(1)),
            ..land
        });
        assert_eq!(Flat(mountains).plan([-3, 5], 1.0), Plan::default());
        assert_eq!(Flat(None).plan([-3, 5], 1.0), Plan::default());
    }

    /// A place whose surveyed heights differ by 10 blocks serves, and by 11 not:
    /// a cell where all do has no village.
    #[test]
    fn uneven_land_has_no_village() {
        for cell in [[-3, 5], [0, 0], [4, -1]] {
            assert!(plan_over(&Slope(10), cell, 1.0).village.is_some());
            assert_eq!(plan_over(&Slope(11), cell, 1.0), Plan::default());
        }
    }

    /// A lower slider leaves villages out and moves none, about as many as it
    /// says, and the cells at the ends of the world plan as others do, without
    /// roads that leave it.
    #[test]
    fn the_slider_leaves_villages_out() {
        let land = Flat::at(62);
        let mut counts = [0; 3];
        for x in 0..200 {
            let [few, half, all] = [0.1, 0.5, 1.0].map(|amount| land.plan([x, -9], amount).village);
            assert!(all.is_some());
            assert!(few.is_none() || few == half);
            assert!(half.is_none() || half == all);
            for (count, village) in counts.iter_mut().zip([few, half, all]) {
                *count += i32::from(village.is_some());
            }
        }
        assert!(
            (10..=30).contains(&counts[0]) && (80..=120).contains(&counts[1]),
            "{counts:?}"
        );

        let side = i64::from(CELL_CHUNKS);
        for (at, roads) in [(ChunkPos::MIN, [3, 2]), (ChunkPos::MAX, [3, 2])] {
            let end = at.div_euclid(side);
            assert_eq!(land.plan([end, 0], 1.0).roads.len(), roads[0]);
            assert_eq!(land.plan([end, end], 1.0).roads.len(), roads[1]);
        }
    }

    /// A road goes round water, and there is none where it would cross it, nor
    /// where the climb makes it dearer than the longest.
    #[test]
    fn the_cheapest_way_goes_round_and_gives_up() {
        // 20 points by 11, the outermost closed.
        let (columns, rows) = (20, 11);
        let level = vec![Some(5); columns * rows];
        let (from, to) = (5 * columns + 2, 5 * columns + 17);
        let way = cheapest(&level, columns, from, to).unwrap();
        assert_eq!(way, (from..=to).collect::<Vec<_>>());

        // A lake with one way past it, along the lowest row that is open.
        let mut lake = level.clone();
        for row in 2..rows {
            lake[row * columns + 9] = None;
        }
        let way = cheapest(&lake, columns, from, to).unwrap();
        assert!(way.contains(&(columns + 9)), "{way:?}");
        assert!(way.iter().all(|&point| lake[point].is_some()));
        // Closed: only the outermost row is left, which no road takes.
        lake[columns + 9] = None;
        assert_eq!(cheapest(&lake, columns, from, to), None);
        // A cliff: of 28 blocks it costs 47 040 to climb, which leaves enough for
        // the 15 steps, and of 30 more than a road may.
        let cliff = |height: i64| -> Vec<_> {
            let point = |index| Some(if index % columns < 9 { 5 } else { 5 + height });
            (0..columns * rows).map(point).collect()
        };
        assert!(cheapest(&cliff(28), columns, from, to).is_some());
        assert_eq!(cheapest(&cliff(30), columns, from, to), None);
        // A difference whose square is beyond every number.
        assert_eq!(cheapest(&cliff(1 << 40), columns, from, to), None);
    }

    /// A road between two villages that stand far above or below each other is not
    /// built where the land leaves it no room to climb, though the way is open.
    #[test]
    fn a_steep_road_is_not_built() {
        let level = vec![Some(62); POINTS * POINTS];
        let village = |height| Village {
            x: CELL / 2,
            z: CELL / 2,
            height,
        };
        for south in [false, true] {
            let to = |height| road([(village(62), &level), (village(height), &level)], south);
            // The ways are the same: only the heights at their ends differ.
            assert!(to(62).is_some() && to(70).is_some());
            assert_eq!(to(262), None);
            assert_eq!(to(-138), None);
        }
    }

    /// A copy reads each region once while it is among the last 16, and again
    /// after.
    #[test]
    fn a_copy_keeps_the_regions_it_read_last() {
        let mut country = Country {
            seed: 1,
            amount: 1.0,
            no_village_in: None,
            kept: VecDeque::new(),
        };
        let plan = Flat::at(62).plan([0, 0], 1.0).bytes();
        let mut read = |cx: i64| {
            let mut asked = false;
            let cell = country.cell([cx, -1], || {
                asked = true;
                Some(plan.clone())
            });
            let (cell, first) = cell.unwrap();
            assert!(cell.plan.village.is_some() && !cell.huts.is_empty());
            assert_eq!(cell.place, [cx.div_euclid(16), -1]);
            assert_eq!(first, [cx.rem_euclid(16) * 32, 15 * 32]);
            asked
        };
        assert!(read(-1) && !read(-16) && read(-17));
        for region in 0..KEPT as i64 - 2 {
            assert!(read(16 * region));
        }
        assert!(!read(-1));
        assert!(read(16 * 100));
        assert!(!read(-17) && read(-1));
        // A region that could not be made is not taken for an empty one.
        assert!(country.cell([-1600, 0], || None).is_none());
        assert!(country.kept.iter().all(|cell| cell.place != [-100, 0]));
    }

    /// What the village of `cell` has, in blocks of the world: its plan, moved
    /// there, and its huts.
    fn village_at(cell: [i64; 2]) -> (Plan, Village, Vec<Hut>) {
        let mut plan = asked(move |chunk| plan_of(chunk, cell));
        let [x, z] = cell.map(|at| at * CELL);
        for point in plan.roads.iter_mut().flatten() {
            point.x += x as f64;
            point.z += z as f64;
        }
        let mut village = plan.village.expect("a village");
        (village.x, village.z) = (village.x + x, village.z + z);
        let mut huts = huts(stage_seed(), cell, plan.village.unwrap());
        for hut in &mut huts {
            (hut.x, hut.z) = (hut.x + x, hut.z + z);
        }
        (plan, village, huts)
    }

    /// The world around the first village, loaded: on every column of dirt that
    /// is told stands dirt with air over it, so no trunk, but for the huts, and
    /// trees grow beside. Each hut has a floor of stone, walls of brick or wood 4
    /// high, one doorway of 1×3, towards the middle, a roof, and air inside; all
    /// its columns are of the clearing.
    #[test]
    fn the_first_village_has_huts_and_no_tree_on_its_dirt() {
        let (_, village, huts) = village_at(FIRST);
        let r = loaded([village.x, village.height + 20, village.z], "4", 1.0);
        let blocks = r.simulation().game().blocks.unwrap();
        let block = |x, y, z| r.world().block(WorldPos::new(x, y, z));
        let found = asked(move |chunk| dirt(chunk, blocks.dirt, [FIRST].into_iter()));
        let mut open = 0;
        for (&[x, z], height) in &found {
            if x.abs_diff(village.x) > 100 || z.abs_diff(village.z) > 100 {
                continue;
            }
            let height = height.unwrap();
            let in_hut = huts
                .iter()
                .any(|hut| x.abs_diff(hut.x).max(z.abs_diff(hut.z)) <= HUT_HALF as u64);
            if in_hut {
                assert_eq!(block(x, height, z), blocks.stone, "{x}, {z}");
            } else {
                open += 1;
                assert_eq!(block(x, height, z), blocks.dirt, "{x}, {z}");
                assert_eq!(block(x, height + 1, z), BlockId::AIR, "{x}, {z}");
            }
        }
        // The clearing without the huts, and 76 blocks of two roads 5 wide.
        assert!(open > 2000, "{open}");
        let leaves = (village.x - 100..village.x + 100)
            .step_by(2)
            .flat_map(|x| {
                (village.z - 100..village.z + 100)
                    .step_by(2)
                    .map(move |z| (x, z))
            })
            .filter(|&(x, z)| (70..100).any(|y| block(x, y, z) == blocks.leaves))
            .count();
        assert!(leaves > 100, "{leaves}");

        assert!((4..=6).contains(&huts.len()));
        for hut in &huts {
            let mut doorway = Vec::new();
            let mut walls = BTreeSet::new();
            for (dx, dz) in (-3..=3_i64).flat_map(|dz| (-3..=3_i64).map(move |dx| (dx, dz))) {
                let (x, z) = (hut.x + dx, hut.z + dz);
                assert!((x - village.x).pow(2) + (z - village.z).pow(2) <= 24 * 24);
                let up = |up| block(x, village.height + up, z);
                assert_eq!(up(0), blocks.stone);
                assert!([blocks.brick, blocks.wood].contains(&up(5)));
                assert_eq!(up(6), BlockId::AIR);
                for y in 1..=4 {
                    if dx.abs() < 3 && dz.abs() < 3 {
                        assert_eq!(up(y), BlockId::AIR);
                    } else if up(y) == BlockId::AIR {
                        doorway.push([dx, y, dz]);
                    } else {
                        walls.insert(up(y));
                    }
                }
            }
            assert!(
                walls == BTreeSet::from([blocks.brick]) || walls == BTreeSet::from([blocks.wood])
            );
            let [dx, _, dz] = doorway[0];
            assert_eq!(doorway, [1, 2, 3].map(|y| [dx, y, dz]));
            // In the middle of a wall, and nearer to the village's middle than the
            // hut's own is.
            assert!(dx == 0 || dz == 0);
            let away = |x: i64, z: i64| (x - village.x).pow(2) + (z - village.z).pow(2);
            assert!(away(hut.x + dx, hut.z + dz) < away(hut.x, hut.z));
        }
    }

    /// The place where the window lands a player, and 32 blocks around it, are
    /// block by block as without villages.
    #[test]
    fn the_landing_is_as_it_was() {
        let at = terrain::BIOMES_LANDING.position.floor().as_i64vec3();
        let [with, without] = [1.0, 0.0].map(|amount| loaded([at.x, 80, at.z], "4", amount));
        for x in at.x - 32..=at.x + 32 {
            for z in at.z - 32..=at.z + 32 {
                for y in 20..140 {
                    let at = WorldPos::new(x, y, z);
                    assert_eq!(with.world().block(at), without.world().block(at), "{at:?}");
                }
            }
        }
    }

    /// The sandbox, whose player always turns to the next place of a route.
    struct Walker {
        game: Sandbox,
        /// What is left of it, the last place first.
        route: Vec<Vec2>,
    }

    impl Game for Walker {
        fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
            self.game.init(setup)
        }

        fn stages(&self) -> Option<Box<dyn Stages>> {
            self.game.stages()
        }

        fn tick(&mut self, input: &TickInput, world: &mut World) {
            if let (Mode::Walking, Some(body)) = (self.game.mode, self.game.body) {
                let at = Vec2::new(body.position.x, body.position.z);
                while self.route.last().is_some_and(|to| to.distance(at) < 0.4) {
                    self.route.pop();
                }
                if let Some(to) = self.route.last() {
                    // Yaw 0 looks along -Z and grows to the left.
                    self.game.yaw = (at.x - to.x).atan2(at.y - to.y);
                }
            }
            self.game.tick(input, world);
        }

        fn present(&self, input: &PresentInput, frame: &mut Frame) {
            self.game.present(input, frame);
        }
    }

    /// The middle of the top of the block column `(x, z)`.
    fn middle_of(x: i64, z: i64) -> Vec2 {
        Vec2::new(x as f32 + 0.5, z as f32 + 0.5)
    }

    /// The way from the middle of `village` to the rim of its clearing where the
    /// road that starts at `to` leaves it: out through the free place nearest to
    /// that, and then around the huts.
    fn way_out(village: Village, huts: &[Hut], to: Vec2) -> Vec<Vec2> {
        /// Between the huts, whose corners are 18.4 from the middle, and the edge.
        const AROUND: f32 = 21.0;
        let middle = middle_of(village.x, village.z);
        let free = HUT_PLACES
            .map(|[x, z]| [village.x + x, village.z + z])
            .into_iter()
            .filter(|&[x, z]| huts.iter().all(|hut| [hut.x, hut.z] != [x, z]))
            .map(|[x, z]| middle_of(x, z))
            .min_by(|a, b| a.distance(to).total_cmp(&b.distance(to)))
            .expect("at most six of eight are taken");
        let angle = |at: Vec2| (at.y - middle.y).atan2(at.x - middle.x);
        let (start, mut turn) = (angle(free), angle(to) - angle(free));
        if turn.abs() > std::f32::consts::PI {
            turn -= turn.signum() * std::f32::consts::TAU;
        }
        let rim = (0..=8).map(|step| {
            let (sin, cos) = (start + turn * step as f32 / 8.0).sin_cos();
            middle + AROUND * Vec2::new(cos, sin)
        });
        [middle, free].into_iter().chain(rim).collect()
    }

    /// A player walks from the middle of the first village along the road to the
    /// next one and into a hut there. Going where the road goes, it has to jump
    /// now and then, but never onto what is more than a block higher, and between
    /// the clearings it always stands on dirt.
    #[test]
    fn a_player_walks_to_the_next_village_and_into_a_hut() {
        let (plan, first, first_huts) = village_at(FIRST);
        let (_, next, next_huts) = village_at(NEXT);
        let beside = |point: &Point, village: Village| {
            let (dx, dz) = (point.x - village.x as f64, point.z - village.z as f64);
            dx * dx + dz * dz <= CLEARING * CLEARING
        };
        let road = plan
            .roads
            .iter()
            .find(|road| beside(&road[0], first) && beside(&road[road.len() - 1], next));
        let between: Vec<Vec2> = road
            .expect("a road")
            .iter()
            .filter(|point| !beside(point, first) && !beside(point, next))
            .map(|point| Vec2::new(point.x as f32 + 0.5, point.z as f32 + 0.5))
            .collect();
        let hut = next_huts[0];
        let [dx, dz] = hut.door;
        let mut route = way_out(first, &first_huts, between[0]);
        route.extend(&between);
        route.extend(
            way_out(next, &next_huts, between[between.len() - 1])
                .iter()
                .rev(),
        );
        // Before the doorway, two blocks out, and then inside.
        route.push(middle_of(hut.x + 5 * dx, hut.z + 5 * dz));
        route.push(middle_of(hut.x, hut.z));
        let length: f32 = route.windows(2).map(|two| two[0].distance(two[1])).sum();
        assert!(length > 400.0, "{length}");
        route.reverse();

        let start = middle_of(first.x, first.z);
        let feet = Vec3::new(start.x, (first.height + 1) as f32, start.y);
        let eyes = Body::at(feet).eyes();
        let asked = options(WorldKind::Biomes, Opening::View)
            .with("view_distance", "4")
            .with("view", &format!("{},{},{},0,0", eyes.x, eyes.y, eyes.z));
        let game = Walker {
            game: create(&asked),
            route,
        };
        let mut r = Runner::new(game, TickRate::DEFAULT).unwrap();
        r.step();
        r.finish_loading();
        r.input_button(Button::G, true, false);
        r.input_button(Button::G, false, false);
        r.step();
        let body = |r: &Runner<Walker>| r.simulation().game().game.body.unwrap();
        assert_eq!(body(&r).position, feet);

        let dirt = blocks().dirt;
        r.input_button(Button::W, true, false);
        let (mut stood, mut jumps, mut on_road) = (feet.y, 0, 0);
        // Twice the time it takes at 4.5 m/s.
        let most = (length / 4.5 * 2.0) as u32 * TickRate::DEFAULT.hz();
        let mut ticks = 0;
        while !r.simulation().game().route.is_empty() {
            let before = body(&r);
            r.step();
            r.finish_loading();
            let after = body(&r);
            let at = Vec2::new(after.position.x, after.position.z);
            // Against a step: it jumps, as a player does.
            let moved = at.distance(Vec2::new(before.position.x, before.position.z));
            let stopped = after.on_ground && before.on_ground && moved < 0.05;
            jumps += u32::from(stopped && ticks > 10);
            r.input_button(Button::Space, stopped, false);
            if after.on_ground {
                assert!(after.position.y - stood <= 1.0, "from {stood} to {after:?}");
                stood = after.position.y;
                let away = |village: Village| at.distance(middle_of(village.x, village.z));
                if away(first) > 25.0 && away(next) > 25.0 {
                    on_road += 1;
                    let under = WorldPos::new(
                        at.x.floor() as i64,
                        after.position.y as i64 - 1,
                        at.y.floor() as i64,
                    );
                    // The edge of a step is stood on beside it.
                    let block = r.world().block(under);
                    assert!([dirt, BlockId::AIR].contains(&block), "{after:?}");
                }
            }
            ticks += 1;
            assert!(ticks < most, "stuck at {after:?} after {jumps} jumps");
        }
        assert!(on_road > 1000, "{on_road} ticks on the road");
        let end = body(&r).position;
        assert_eq!([end.x.floor() as i64, end.z.floor() as i64], [hut.x, hut.z]);
        assert_eq!(end.y.to_bits(), ((next.height + 1) as f32).to_bits());
    }
}
