//! Biomes (ADRs 0049 and 0050): what a game says of them, and the stage
//! `hive:biomes`, which gives each column the biome whose climate is nearest
//! and blends the heights of the ones near.

use std::sync::Arc;

use hive_world::{BlockId, CHUNK_SIZE, ChunkBlocks, LocalPos};

use crate::columns::{Column, Columns};
use crate::generator::take;
use crate::noise::Fractal;
use crate::sea::{Sea, SeaField};
use crate::seed;
use crate::stage::{Stage, StageContext};
use crate::terrain::{TerrainDef, clamp};

/// The most biomes of a world (ADR 0049): a column keeps its biome in a byte.
const MAX_BIOMES: usize = 256;

/// Layers of the temperature and humidity noise, and each one's strength over
/// the last's: enough to break the zones' round outlines, at a sixth of the
/// noise a biome's land of six octaves takes (the plan of M20).
const CLIMATE_OCTAVES: u8 = 3;
const CLIMATE_ROUGHNESS: f64 = 0.5;

/// How far the climate noise is stretched about 0.5: gradient noise summed
/// over octaves keeps near 0, so that without it the biomes at the edges of
/// the square would be rare. In the plan's prototype 1 % of the land was
/// clamped.
const CLIMATE_SPREAD: f64 = 0.9;

/// The scale of the climate's zones and of the blend between biomes, and the
/// sea, which the game can change in any tick (ADRs 0049 and 0054).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BiomeLayout {
    /// The wavelength of the first octave of the climate's noise, in blocks,
    /// 64..=65 536.
    pub size: f32,
    /// How far in climate beyond the nearest biome another still weighs, in
    /// units of climate, 0.01..=1.
    pub blend: f32,
    /// A factor on every tree's density, 0..=4: 0 grows none.
    pub trees: f32,
    /// The sea, if the land has one.
    pub sea: Option<Sea>,
}

impl BiomeLayout {
    /// The settings brought into their ranges, a NaN becoming the minimum.
    pub(crate) fn clamped(self) -> Self {
        Self {
            size: clamp(self.size, 64.0, 65_536.0),
            blend: clamp(self.blend, 0.01, 1.0),
            trees: clamp(self.trees, 0.0, 4.0),
            sea: self.sea.and_then(Sea::clamped),
        }
    }
}

/// The blocks of a biome's columns that reach a height, such as snow on the
/// top of mountains.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HighGround {
    /// The height, in blocks, -65 536..=65 536: a column at least this high
    /// uses these blocks instead of its biome's surface and soil.
    pub from: f32,
    /// The top block of such a column.
    pub surface: BlockId,
    /// The blocks just under it, `soil_depth` of them.
    pub soil: BlockId,
}

/// One biome: a climate, the shape and blocks of its land and, optionally,
/// other blocks above a height.
#[derive(Debug, Clone, PartialEq)]
pub struct Biome {
    /// Its `namespace:name`, which orders the biomes and seeds its noise, so
    /// that renaming one changes its hills. The caller checks it: a name
    /// without `:` could be that of one of the climate's noises.
    pub name: String,
    /// 0..=1.
    pub temperature: f32,
    /// 0..=1.
    pub humidity: f32,
    /// The shape of its hills and the blocks of its land.
    pub land: TerrainDef,
    /// Other blocks above a height.
    pub high: Option<HighGround>,
}

impl Biome {
    fn clamped(self) -> Self {
        Self {
            temperature: clamp(self.temperature, 0.0, 1.0),
            humidity: clamp(self.humidity, 0.0, 1.0),
            land: self.land.clamped(),
            high: self.high.map(|high| HighGround {
                from: clamp(high.from, -65_536.0, 65_536.0),
                ..high
            }),
            ..self
        }
    }

    /// The top block of a column of this biome whose surface is at `height`,
    /// and the soil under it.
    pub(crate) fn top(&self, height: i64) -> (BlockId, BlockId) {
        match self.high {
            Some(high) if height as f64 >= f64::from(high.from) => (high.surface, high.soil),
            _ => (self.land.surface, self.land.soil),
        }
    }
}

/// The biomes of a world, sorted by name, so that the order they were given
/// in changes nothing. Cheap to clone.
#[derive(Debug, Clone, PartialEq)]
pub struct Biomes(Arc<[Biome]>);

impl Biomes {
    /// The biomes with every setting brought into its range, a NaN becoming
    /// the minimum, sorted by name.
    ///
    /// # Panics
    ///
    /// If there are none, more than 256, or two of one name: the caller has
    /// checked what a game gave.
    pub fn new(biomes: Vec<Biome>) -> Self {
        assert!(
            (1..=MAX_BIOMES).contains(&biomes.len()),
            "{} biomes: there must be 1 to {MAX_BIOMES}",
            biomes.len()
        );
        let mut biomes: Vec<Biome> = biomes.into_iter().map(Biome::clamped).collect();
        biomes.sort_by(|a, b| a.name.cmp(&b.name));
        if let Some(pair) = biomes.windows(2).find(|pair| pair[0].name == pair[1].name) {
            panic!("two biomes are named {:?}", pair[0].name);
        }
        Self(biomes.into())
    }

    /// The biomes, in the order of their names: the one [`Ground::biome`]
    /// indexes.
    ///
    /// [`Ground::biome`]: crate::Ground::biome
    pub fn as_slice(&self) -> &[Biome] {
        &self.0
    }

    /// Appends the biomes to `out`, as [`WorldGenDef::encode`] does.
    ///
    /// [`WorldGenDef::encode`]: crate::WorldGenDef::encode
    pub(crate) fn encode(&self, out: &mut Vec<u8>) {
        // At most 256, checked by `new`.
        out.extend_from_slice(&(self.0.len() as u16).to_le_bytes());
        for biome in self.0.iter() {
            // Taken apart whole, so that a new setting does not compile until
            // it is encoded.
            let Biome {
                name,
                temperature,
                humidity,
                land,
                high,
            } = biome;
            // A name is far shorter than 4 GB.
            out.extend_from_slice(&(name.len() as u32).to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&temperature.to_le_bytes());
            out.extend_from_slice(&humidity.to_le_bytes());
            land.encode(out);
            out.push(u8::from(high.is_some()));
            if let Some(HighGround {
                from,
                surface,
                soil,
            }) = *high
            {
                out.extend_from_slice(&from.to_le_bytes());
                out.extend_from_slice(&surface.to_bits().to_le_bytes());
                out.extend_from_slice(&soil.to_bits().to_le_bytes());
            }
        }
    }

    /// The biomes [`encode`](Self::encode) wrote at the start of `bytes`,
    /// which moves past them.
    ///
    /// # Panics
    ///
    /// May panic on bytes that `encode` did not write.
    pub(crate) fn decode(bytes: &mut &[u8]) -> Self {
        let count = u16::from_le_bytes(take(bytes));
        let biomes = (0..count)
            .map(|_| {
                let length = u32::from_le_bytes(take(bytes)) as usize;
                let (name, rest) = bytes.split_at(length);
                *bytes = rest;
                let name = std::str::from_utf8(name)
                    .expect("bytes that `encode` wrote")
                    .to_owned();
                let temperature = f32::from_le_bytes(take(bytes));
                let humidity = f32::from_le_bytes(take(bytes));
                let land = TerrainDef::decode(bytes);
                let [has_high] = take(bytes);
                let high = (has_high != 0).then(|| HighGround {
                    from: f32::from_le_bytes(take(bytes)),
                    surface: BlockId::from_bits(u16::from_le_bytes(take(bytes))),
                    soil: BlockId::from_bits(u16::from_le_bytes(take(bytes))),
                });
                Biome {
                    name,
                    temperature,
                    humidity,
                    land,
                    high,
                }
            })
            .collect();
        Self::new(biomes)
    }
}

/// The ground of one block column of a world of biomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Spot {
    /// The height of the surface block.
    pub(crate) height: i64,
    /// The index of the biome whose climate is nearest.
    pub(crate) biome: usize,
    /// Whether the column is a beach of the sea.
    pub(crate) beach: bool,
}

/// The noise of the climate, of each biome's land and of the sea, in one world:
/// what says the ground of any column.
pub(crate) struct BiomeField {
    biomes: Biomes,
    /// Clamped.
    blend: f64,
    temperature: Fractal,
    humidity: Fractal,
    /// One per biome, in the same order.
    land: Vec<Fractal>,
    sea: Option<SeaField>,
}

impl BiomeField {
    /// The field of the world in which the stage has the seed `stage_seed`.
    /// `layout` must be clamped.
    pub(crate) fn new(stage_seed: u64, layout: BiomeLayout, biomes: &Biomes) -> Self {
        let climate = |name| {
            Fractal::new(
                seed::stage_seed(stage_seed, name),
                f64::from(layout.size),
                CLIMATE_OCTAVES,
                CLIMATE_ROUGHNESS,
            )
        };
        Self {
            blend: f64::from(layout.blend),
            temperature: climate("temperature"),
            humidity: climate("humidity"),
            land: biomes
                .as_slice()
                .iter()
                .map(|biome| {
                    let land = biome.land;
                    Fractal::new(
                        seed::stage_seed(stage_seed, &biome.name),
                        f64::from(land.wavelength),
                        land.octaves,
                        f64::from(land.roughness),
                    )
                })
                .collect(),
            biomes: biomes.clone(),
            sea: layout.sea.map(|sea| SeaField::new(stage_seed, sea)),
        }
    }

    /// The sea of this world, clamped.
    pub(crate) fn sea(&self) -> Option<Sea> {
        self.sea.as_ref().map(SeaField::def)
    }

    /// The biomes whose land this is the noise of.
    pub(crate) fn biomes(&self) -> &Biomes {
        &self.biomes
    }

    /// The temperature and humidity at `(x, z)`, each in 0..=1.
    fn climate(&self, x: f64, z: f64) -> [f64; 2] {
        [&self.temperature, &self.humidity]
            .map(|noise| (0.5 + CLIMATE_SPREAD * noise.sample(x, z)).clamp(0.0, 1.0))
    }

    /// The height at `(x, z)` before it is floored to a block, the sea
    /// included, and the index of the biome whose climate is nearest, the
    /// first by name in a tie.
    #[cfg(test)]
    pub(crate) fn unfloored(&self, x: f64, z: f64) -> (f64, usize) {
        let (height, biome, _) = self.shape(x, z);
        (height, biome)
    }

    /// As [`unfloored`](Self::unfloored), with whether the column is near
    /// enough the sea's shore to be beach.
    fn shape(&self, x: f64, z: f64) -> (f64, usize, bool) {
        let [temperature, humidity] = self.climate(x, z);
        let distance = |biome: &Biome| {
            let t = temperature - f64::from(biome.temperature);
            let h = humidity - f64::from(biome.humidity);
            (t * t + h * h).sqrt()
        };
        let biomes = self.biomes.as_slice();
        let (mut nearest, mut least) = (0, f64::INFINITY);
        for (index, biome) in biomes.iter().enumerate() {
            let d = distance(biome);
            if d < least {
                (nearest, least) = (index, d);
            }
        }
        let blended = || self.blended(x, z, distance, least);
        match &self.sea {
            Some(sea) => {
                let c = sea.sample(x, z);
                (sea.height(c, blended), nearest, sea.near_shore(c))
            }
            None => (blended(), nearest, false),
        }
    }

    /// The land's height at `(x, z)`, the sea aside: the mean of the heights
    /// of the biomes near in climate to the nearest one, which is `least` far.
    fn blended(&self, x: f64, z: f64, distance: impl Fn(&Biome) -> f64, least: f64) -> f64 {
        let biomes = self.biomes.as_slice();
        // The nearest one weighs 1, so the total is never 0. Biomes that weigh
        // nothing are skipped, so that one far away in climate leaves the sums
        // bit for bit as they were.
        let (mut sum, mut total) = (0.0, 0.0);
        let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
        for (biome, noise) in biomes.iter().zip(&self.land) {
            let beyond = distance(biome) - least;
            if beyond >= self.blend {
                continue;
            }
            let t = 1.0 - beyond / self.blend;
            let weight = t * t * (3.0 - 2.0 * t);
            let height = biome.land.height_at(noise.sample(x, z));
            sum += weight * height;
            total += weight;
            low = low.min(height);
            high = high.max(height);
        }
        // Against rounding: the weighted mean of equal heights can come out a
        // hair below them, which floors a block down.
        (sum / total).clamp(low, high)
    }

    /// The ground of the block column `(x, z)`.
    pub(crate) fn at(&self, x: i64, z: i64) -> Spot {
        // Exact up to 2^53 blocks, as in the hills (ADR 0024).
        let (height, biome, near_shore) = self.shape(x as f64, z as f64);
        let height = height.floor() as i64;
        let beach = near_shore
            && self.sea().is_some_and(|sea| {
                let level = sea.level_block();
                (level..=level + i64::from(sea.beach_height)).contains(&height)
            });
        Spot {
            height,
            biome,
            beach,
        }
    }

    /// The sea, if the surface at `height` is under its water.
    pub(crate) fn sea_over(&self, height: i64) -> Option<Sea> {
        self.sea().filter(|sea| height < sea.level_block())
    }

    /// The top block of a column of the biome of index `biome` whose surface is
    /// at `height` and is a beach or not, and the soil under it.
    pub(crate) fn top(&self, biome: usize, height: i64, beach: bool) -> (BlockId, BlockId) {
        match self.sea() {
            Some(sea) if height < sea.level_block() => (sea.floor, sea.floor),
            Some(sea) if beach => (sea.beach, sea.beach),
            _ => self.biomes.as_slice()[biome].top(height),
        }
    }

    /// The columns of the chunk that starts at `(x, z)`.
    pub(crate) fn column(&self, x: i64, z: i64) -> Column {
        Column::new(|local_x, local_z| {
            kept(self.at(x + i64::from(local_x), z + i64::from(local_z)))
        })
    }
}

/// A spot as a [`Column`] keeps it.
pub(crate) fn kept(spot: Spot) -> (i32, u8, bool) {
    (
        // Within 65 536 + 4096 of zero, once clamped.
        i32::try_from(spot.height).expect("a clamped height"),
        // At most 256 biomes.
        u8::try_from(spot.biome).expect("an index of a biome"),
        spot.beach,
    )
}

/// The lowest that any column of `biomes` can be, and the highest ground or
/// water: the bounds of every biome's heights, which the weighted mean stays
/// between, and the sea's bed and level.
pub(crate) fn ground_bounds(biomes: &Biomes, sea: Option<Sea>) -> (i64, i64) {
    let lands = biomes.as_slice().iter().map(|biome| &biome.land);
    let bound = |land: &TerrainDef, value| land.height_at(value).floor() as i64;
    let lowest = lands.clone().map(|land| bound(land, -1.0)).min();
    let highest = lands.map(|land| bound(land, 1.0)).max();
    let lowest = lowest.expect("at least one biome");
    let highest = highest.expect("at least one biome");
    sea.map_or((lowest, highest), |sea| {
        (
            lowest.min(sea.lowest_block()),
            highest.max(sea.level_block()),
        )
    })
}

/// What lies under the soil of some biomes.
#[derive(Debug, Clone, Copy)]
struct Underground {
    /// The deepest soil of them, in blocks.
    depth: i64,
    /// Their rock, if they all have the same one.
    rock: Option<BlockId>,
}

impl Underground {
    /// `lands` must not be empty.
    fn of<'a>(lands: impl Iterator<Item = &'a TerrainDef>) -> Self {
        let mut depth = 0;
        let mut rocks = None;
        let mut shared = true;
        for land in lands {
            depth = depth.max(i64::from(land.soil_depth));
            shared &= *rocks.get_or_insert(land.rock) == land.rock;
        }
        Self {
            depth,
            rock: rocks.filter(|_| shared),
        }
    }
}

/// The biomes stage.
pub(crate) struct BiomeStage {
    /// The world's noise of this stage, seeded with its stage seed, shared
    /// with the generator and the tree stage.
    field: Arc<BiomeField>,
    /// No ground is lower than this, and no ground or water higher than
    /// `highest` ([`ground_bounds`]).
    lowest: i64,
    highest: i64,
    /// Under every biome.
    underground: Underground,
    /// The columns worked out so far, shared with the generator, which can
    /// throw them away, and with the tree stage.
    columns: Arc<Columns>,
}

impl BiomeStage {
    /// The stage's name, which its seed comes from.
    pub(crate) const NAME: &'static str = "hive:biomes";

    pub(crate) fn new(field: Arc<BiomeField>) -> Self {
        let (lowest, highest) = ground_bounds(field.biomes(), field.sea());
        let underground =
            Underground::of(field.biomes().as_slice().iter().map(|biome| &biome.land));
        Self {
            field,
            lowest,
            highest,
            underground,
            columns: Arc::default(),
        }
    }

    /// The store of the columns this stage keeps.
    pub(crate) fn columns(&self) -> Arc<Columns> {
        Arc::clone(&self.columns)
    }

    /// Under the biomes that `column` has.
    fn underground_of(&self, column: &Column) -> Underground {
        let mut present = [false; MAX_BIOMES];
        for &biome in column.biomes() {
            present[usize::from(biome)] = true;
        }
        Underground::of(
            self.field
                .biomes()
                .as_slice()
                .iter()
                .zip(present)
                .filter(|&(_, present)| present)
                .map(|(biome, _)| &biome.land),
        )
    }
}

impl Stage for BiomeStage {
    // The trait ties the name to `self`; other stages may build theirs.
    #[allow(clippy::unnecessary_literal_bound)]
    fn name(&self) -> &str {
        Self::NAME
    }

    fn run(&self, context: &StageContext, blocks: &mut ChunkBlocks) {
        let position = context.position();
        let origin = position.origin();
        let bottom = origin.y;
        // Not `bottom + 32 - 1`, which overflows in the last chunk of the world.
        let top = bottom + i64::from(CHUNK_SIZE - 1);
        // A chunk wholly above or below every column needs no noise.
        if bottom > self.highest {
            return;
        }
        let Underground { depth, rock } = self.underground;
        if top < self.lowest - depth
            && let Some(rock) = rock
        {
            blocks.fill(rock);
            return;
        }
        let column = self.columns.get_or_make([position.x(), position.z()], || {
            self.field.column(origin.x, origin.z)
        });
        // The same two shortcuts, with the bounds of this column's heights and
        // the biomes it has.
        if bottom > i64::from(column.high()) {
            // Above the ground there is only water, up to the level.
            match self.field.sea() {
                Some(sea) if bottom <= sea.level_block() => {
                    if top <= sea.level_block() {
                        blocks.fill(sea.water);
                        return;
                    }
                }
                _ => return,
            }
        }
        if top < i64::from(column.low()) {
            let Underground { depth, rock } = self.underground_of(&column);
            if top < i64::from(column.low()) - depth
                && let Some(rock) = rock
            {
                blocks.fill(rock);
                return;
            }
        }
        let biomes = self.field.biomes().as_slice();
        let side = CHUNK_SIZE as u8;
        for z in 0..side {
            for x in 0..side {
                let height = i64::from(column.height(x, z));
                let index = usize::from(column.biome(x, z));
                let biome = &biomes[index];
                let (surface, soil) = self.field.top(index, height, column.beach(x, z));
                let depth = i64::from(biome.land.soil_depth);
                let sea = self.field.sea_over(height);
                let filled = sea.map_or(height, Sea::level_block);
                for y in 0..side {
                    let block_y = bottom + i64::from(y);
                    if block_y > filled {
                        break;
                    }
                    let id = if block_y > height {
                        // Above the ground and at most the level: under water.
                        sea.map_or(BlockId::AIR, |sea| sea.water)
                    } else if block_y == height {
                        surface
                    } else if block_y >= height - depth {
                        soil
                    } else {
                        biome.land.rock
                    };
                    let local = LocalPos::new(x, y, z).expect("below the chunk's side");
                    blocks.set(local, id);
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "biomes/tests.rs"]
mod tests;
