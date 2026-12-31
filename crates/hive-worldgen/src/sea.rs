//! The sea (ADRs 0053 and 0054): what a game says of it, and the rules that
//! pull the land of a world of biomes down to it.
//!
//! A third field of noise, apart from the climate, says where the sea is: with
//! `c` its value at a column (below 0 is sea, above is land), and
//! `w = coast * 1.25 / size` the value it rises by in `coast` blocks where it
//! is 0, the height of the column before it is floored is
//!
//! - `level - depth * s(-c / 3w)` where `c < 0`, the bed, which needs no noise
//!   of the land;
//! - `level + (land - level) * s(c / w)` where `0 <= c < w`, the coast;
//! - the biomes' `land` itself, bit for bit, anywhere else.
//!
//! `s(t)` is `t²(3 - 2t)` with `t` clamped to 0..=1. Water stands from the
//! block above any ground below the level up to the level, so low land far
//! inland is a lake. A column takes the sea's floor block when under water,
//! the beach block when it is at most `beach_height` above the level and
//! `0 <= c < w / 2`, and its biome's blocks otherwise; its rock and soil depth
//! are always its biome's.

use hive_world::BlockId;

use crate::generator::take;
use crate::noise::Fractal;
use crate::seed;
use crate::terrain::clamp;

/// The name of the sea's noise among the seeds of the biomes stage. No biome
/// has a name without `:`, so it cannot be one of theirs.
const NAME: &str = "sea";

/// Layers of the sea's noise, and each one's strength over the last's
/// (ADR 0053 and the plan of M22a, with which the constants below were
/// measured).
const OCTAVES: u8 = 5;
const ROUGHNESS: f64 = 0.5;

/// The noise's slope, per wavelength, where it is 0, at the median column.
const SLOPE: f64 = 1.25;

/// `u + CUBIC u³` times `LINEAR`, with `u = 1 - 2 share`, fits the measured
/// quantiles of the noise: the share of the columns where `c < 0` is within 3
/// points of `share` from 0.05 to 0.95.
const LINEAR: f64 = 0.235;
const CUBIC: f64 = 0.09;

/// The least and most a sea can cover, where it covers anything.
const SHARES: [f32; 2] = [0.05, 0.95];

/// A sea of a world of biomes, which the game can change in any tick
/// (ADR 0054).
///
/// A setting outside its range is clamped to it, and a NaN becomes the
/// minimum, except for `share`
/// ([`WorldGenDef::clamped`](crate::WorldGenDef::clamped)).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sea {
    /// The height of the top block of the water, rounded down,
    /// -65 536..=65 536.
    pub level: f32,
    /// About how much of the world is sea, 0.05..=0.95. 0, a negative number
    /// or a NaN means no sea: the definition is the one without it.
    pub share: f32,
    /// The wavelength of the first octave of the sea's noise, in blocks,
    /// 64..=65 536: how large seas and continents are.
    pub size: f32,
    /// The blocks from the shore to land at its full height, 1..=4096.
    pub coast: f32,
    /// How deep the open sea is, in blocks, 1..=4096.
    pub depth: f32,
    /// The blocks above the level that can be beach, 0..=32.
    pub beach_height: u8,
    /// The block of the water; air leaves the sea's bed dry.
    pub water: BlockId,
    /// The top blocks of ground under water.
    pub floor: BlockId,
    /// The top blocks of the beach.
    pub beach: BlockId,
}

impl Sea {
    /// The sea with its settings brought into their ranges and the level
    /// rounded down, or `None` if there is none.
    pub(crate) fn clamped(self) -> Option<Self> {
        if self.share.is_nan() || self.share <= 0.0 {
            return None;
        }
        Some(Self {
            level: clamp(self.level, -65_536.0, 65_536.0).floor(),
            share: self.share.clamp(SHARES[0], SHARES[1]),
            size: clamp(self.size, 64.0, 65_536.0),
            coast: clamp(self.coast, 1.0, 4096.0),
            depth: clamp(self.depth, 1.0, 4096.0),
            beach_height: self.beach_height.min(32),
            ..self
        })
    }

    /// The level as a block. The sea must be clamped.
    pub(crate) fn level_block(self) -> i64 {
        // A whole number within 65 536 of zero, so the cast is exact.
        self.level as i64
    }

    /// The lowest block of the bed. The sea must be clamped.
    pub(crate) fn lowest_block(self) -> i64 {
        (f64::from(self.level) - f64::from(self.depth)).floor() as i64
    }

    /// Appends the settings to `out`, as
    /// [`WorldGenDef::encode`](crate::WorldGenDef::encode) does.
    pub(crate) fn encode(&self, out: &mut Vec<u8>) {
        // Taken apart whole, so that a new setting does not compile until it
        // is encoded.
        let Self {
            level,
            share,
            size,
            coast,
            depth,
            beach_height,
            water,
            floor,
            beach,
        } = *self;
        for number in [level, share, size, coast, depth] {
            out.extend_from_slice(&number.to_le_bytes());
        }
        out.push(beach_height);
        for block in [water, floor, beach] {
            out.extend_from_slice(&block.to_bits().to_le_bytes());
        }
    }

    /// The settings [`encode`](Self::encode) wrote at the start of `bytes`,
    /// which moves past them.
    ///
    /// # Panics
    ///
    /// May panic on bytes that `encode` did not write.
    pub(crate) fn decode(bytes: &mut &[u8]) -> Self {
        // The fields are read in the order `encode` writes them.
        let [level, share, size, coast, depth] =
            std::array::from_fn(|_| f32::from_le_bytes(take(bytes)));
        let [beach_height] = take(bytes);
        let [water, floor, beach] =
            std::array::from_fn(|_| BlockId::from_bits(u16::from_le_bytes(take(bytes))));
        Self {
            level,
            share,
            size,
            coast,
            depth,
            beach_height,
            water,
            floor,
            beach,
        }
    }
}

/// `t²(3 - 2t)` of `t` clamped to 0..=1.
fn smooth(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The sea's noise in one world, with what follows from its settings.
pub(crate) struct SeaField {
    /// Clamped.
    def: Sea,
    noise: Fractal,
    /// What is added to the noise, so that the share asked for is under 0.
    shift: f64,
    /// `w`: how much `c` rises over `coast` blocks.
    width: f64,
}

impl SeaField {
    /// The field of the world in which the biomes stage has the seed
    /// `stage_seed`. `def` must be clamped.
    pub(crate) fn new(stage_seed: u64, def: Sea) -> Self {
        let u = 1.0 - 2.0 * f64::from(def.share);
        Self {
            noise: Fractal::new(
                seed::stage_seed(stage_seed, NAME),
                f64::from(def.size),
                OCTAVES,
                ROUGHNESS,
            ),
            shift: LINEAR * u + CUBIC * u * u * u,
            width: f64::from(def.coast) * SLOPE / f64::from(def.size),
            def,
        }
    }

    /// The settings of the sea.
    pub(crate) fn def(&self) -> Sea {
        self.def
    }

    /// `c` at `(x, z)`: below 0 is sea.
    pub(crate) fn sample(&self, x: f64, z: f64) -> f64 {
        self.noise.sample(x, z) + self.shift
    }

    /// The height, before it is floored, of a column where the field is `c`
    /// and the biomes' land is `land`, which is not asked for in the sea.
    pub(crate) fn height(&self, c: f64, land: impl FnOnce() -> f64) -> f64 {
        let level = f64::from(self.def.level);
        if c < 0.0 {
            level - f64::from(self.def.depth) * smooth(-c / (3.0 * self.width))
        } else if c < self.width {
            level + (land() - level) * smooth(c / self.width)
        } else {
            // Not through the formula above, which would change the bits.
            land()
        }
    }

    /// Whether a column where the field is `c` is near enough the shore to be
    /// beach.
    pub(crate) fn near_shore(&self, c: f64) -> bool {
        (0.0..self.width / 2.0).contains(&c)
    }
}

#[cfg(test)]
#[path = "sea/tests.rs"]
mod tests;
