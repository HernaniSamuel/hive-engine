//! Gradient noise in two dimensions and its sum over octaves, in `f64`
//! (ADR 0019). Only exact IEEE 754 operations, so every platform gets the same
//! bits. Changing anything here changes every generated world.
//!
//! What a sample goes through is `#[inline]`, down to the last function: callers
//! are in other crates, and without it the `load` benchmarks of `hive-worldgen`
//! take 3 to 6 % longer, also if only [`Fractal::sample`] has it.

use std::f64::consts::{FRAC_1_SQRT_2, SQRT_2};

use crate::seed::mix;

/// The eight unit gradients, the axes and the diagonals, counterclockwise from
/// +x. The top 3 bits of a corner's hash index it.
const GRADIENTS: [[f64; 2]; 8] = [
    [1.0, 0.0],
    [FRAC_1_SQRT_2, FRAC_1_SQRT_2],
    [0.0, 1.0],
    [-FRAC_1_SQRT_2, FRAC_1_SQRT_2],
    [-1.0, 0.0],
    [-FRAC_1_SQRT_2, -FRAC_1_SQRT_2],
    [0.0, -1.0],
    [FRAC_1_SQRT_2, -FRAC_1_SQRT_2],
];

/// 2^32, which brings a 32-bit integer to 0..1.
const TWO_POW_32: f64 = 4_294_967_296.0;

/// The gradient at the corner `(x, z)` of the grid of seed `seed`.
#[inline]
fn gradient(seed: u64, x: i64, z: i64) -> [f64; 2] {
    let hash = mix(mix(seed ^ x.cast_unsigned()) ^ z.cast_unsigned());
    GRADIENTS[(hash >> 61) as usize]
}

/// Perlin's smoothstep, `6t^5 - 15t^4 + 10t^3`: its first and second
/// derivatives are 0 at both ends, so cells join without a crease.
#[inline]
fn fade(t: f64) -> f64 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

#[inline]
fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

/// Gradient noise at `(x, z)`, in cells: in -1..=1 up to rounding, continuous,
/// and 0 at every cell corner.
#[inline]
fn noise(seed: u64, x: f64, z: f64) -> f64 {
    let (floor_x, floor_z) = (x.floor(), z.floor());
    let (cell_x, cell_z) = (floor_x as i64, floor_z as i64);
    let (tx, tz) = (x - floor_x, z - floor_z);
    // The corner's gradient dotted with the offset from that corner.
    let corner = |dx: u8, dz: u8| {
        // Wrapping: far enough out the cell saturates at `i64::MAX`, and its
        // far corner wraps rather than panics. The terrain has no detail left
        // there (ADR 0024).
        let [gx, gz] = gradient(
            seed,
            cell_x.wrapping_add(i64::from(dx)),
            cell_z.wrapping_add(i64::from(dz)),
        );
        gx * (tx - f64::from(dx)) + gz * (tz - f64::from(dz))
    };
    let u = fade(tx);
    let near = lerp(corner(0, 0), corner(1, 0), u);
    let far = lerp(corner(0, 1), corner(1, 1), u);
    // With unit gradients the blend reaches at most sqrt(2) / 2.
    lerp(near, far, fade(tz)) * SQRT_2
}

/// One layer of a [`Fractal`].
#[derive(Clone, Debug)]
struct Octave {
    seed: u64,
    /// Blocks per cell.
    wavelength: f64,
    strength: f64,
    /// Where block 0 falls within a cell, on x and z, each in 0..1. Without it
    /// every octave would be 0 at the same blocks, whatever the seed.
    offset: [f64; 2],
}

/// Brings `v` into `min..=max`, and NaN to `min`. Not `f64::max`, which does
/// not fix the sign of a zero.
fn clamp(v: f64, min: f64, max: f64) -> f64 {
    if v.is_nan() { min } else { v.clamp(min, max) }
}

/// Smooth noise over a plane: a sum of octaves, each with half the wavelength
/// of the one before and `roughness` times its strength.
///
/// Making one costs a few hash steps an octave, so a caller makes it once and
/// samples it for every column.
#[derive(Clone, Debug)]
pub struct Fractal {
    octaves: Vec<Octave>,
    /// The sum of the strengths, at least the first one's 1.
    total: f64,
}

impl Fractal {
    /// The noise of seed `seed`. Another seed gives other noise everywhere.
    ///
    /// - `wavelength`: the size of the largest features, in blocks; at least 1.
    /// - `octaves`: how many layers of detail, 1 to 8.
    /// - `roughness`: the strength of each octave over that of the one before,
    ///   0 to 1. At 0 only the first counts.
    ///
    /// A number outside its range is brought to the nearer end, and NaN to the
    /// lower one.
    pub fn new(seed: u64, wavelength: f64, octaves: u8, roughness: f64) -> Self {
        // The ranges of `hive_worldgen::TerrainDef`, without its upper limit of
        // the wavelength: a longer one only gives flatter noise.
        let mut wavelength = clamp(wavelength, 1.0, f64::INFINITY);
        let octaves = octaves.clamp(1, 8);
        let roughness = clamp(roughness, 0.0, 1.0);
        let mut strength = 1.0;
        let mut total = 0.0;
        let octaves = (0..octaves)
            .map(|o| {
                let seed = mix(seed ^ u64::from(o));
                // One word gives both offsets: its high and low halves.
                let bits = mix(seed);
                let octave = Octave {
                    seed,
                    wavelength,
                    strength,
                    offset: [bits >> 32, bits & u64::from(u32::MAX)]
                        .map(|half| half as f64 / TWO_POW_32),
                };
                total += strength;
                wavelength /= 2.0;
                strength *= roughness;
                octave
            })
            .collect();
        Self { octaves, total }
    }

    /// The value at the block column `(x, z)`, in -1..=1, its mean near 0. The
    /// far ends are rare, and rarer with more octaves.
    ///
    /// Any two finite numbers in the range of an `i64` will do. Beyond some
    /// 2^53 blocks an `f64` skips columns and the noise loses its detail. An
    /// infinite coordinate or NaN gives NaN.
    #[inline]
    pub fn sample(&self, x: f64, z: f64) -> f64 {
        let sum: f64 = self
            .octaves
            .iter()
            .map(|o| {
                let [offset_x, offset_z] = o.offset;
                let value = noise(
                    o.seed,
                    x / o.wavelength + offset_x,
                    z / o.wavelength + offset_z,
                );
                value * o.strength
            })
            .sum();
        (sum / self.total).clamp(-1.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_stays_within_minus_one_and_one() {
        // At a cell's centre with all four gradients pointing at it, or away,
        // the factor sqrt(2) gives 1 plus a rounding error, which the sum of
        // the octaves clamps away.
        const ROUNDING: f64 = 1e-15;
        // 20 samples per cell over cells of both signs.
        let (mut low, mut high) = (0.0_f64, 0.0_f64);
        for seed in 0..4 {
            let one = Fractal::new(seed, 1.0, 1, 0.0);
            for i in -200..200 {
                for j in -200..200 {
                    let (x, z) = (f64::from(i) * 0.05, f64::from(j) * 0.05);
                    let value = noise(seed, x, z);
                    low = low.min(value);
                    high = high.max(value);
                    assert!((-1.0..=1.0).contains(&one.sample(x, z)));
                }
            }
        }
        // Near both ends, so the factor is neither missing nor too large.
        assert!((-1.0 - ROUNDING..-0.5).contains(&low), "lowest {low}");
        assert!(high > 0.5 && high <= 1.0 + ROUNDING, "highest {high}");
    }

    #[test]
    fn noise_is_continuous_across_cells_and_at_negative_coordinates() {
        // Steeper than the noise ever is: each blend rises at most 15 / 8 per
        // cell, between values less than 3 apart before the factor sqrt(2).
        const SLOPE: f64 = 12.0;
        const STEP: f64 = 1e-6;
        for cell in -5..=5 {
            for k in 0..100 {
                let edge = f64::from(cell);
                let along = f64::from(k) * 0.137 - 7.0;
                for (before, after) in [
                    ((edge - STEP, along), (edge + STEP, along)),
                    ((along, edge - STEP), (along, edge + STEP)),
                ] {
                    let jump = noise(3, before.0, before.1) - noise(3, after.0, after.1);
                    assert!(jump.abs() <= SLOPE * 2.0 * STEP, "{before:?}: {jump}");
                }
            }
        }
    }

    #[test]
    fn two_seeds_differ_at_multiples_of_the_wavelength() {
        let fractal = |seed| Fractal::new(seed, 160.0, 5, 0.5);
        let (a, b) = (fractal(1), fractal(2));
        for i in -3..=3 {
            for j in -3..=3 {
                let (x, z) = (f64::from(i) * 160.0, f64::from(j) * 160.0);
                assert_ne!(
                    a.sample(x, z).to_bits(),
                    b.sample(x, z).to_bits(),
                    "{x} {z}"
                );
            }
        }
    }

    #[test]
    fn each_octave_has_half_the_wavelength_and_roughness_times_the_strength() {
        const SEED: u64 = 11;
        let (wavelength, roughness) = (96.0, 0.75);
        let fractal = Fractal::new(SEED, wavelength, 3, roughness);
        // Octave `o` on its own, with its seed and offsets.
        let value = |o: u64, x: f64, z: f64| {
            let seed = mix(SEED ^ o);
            let bits = mix(seed);
            let cell = wavelength / f64::from(1_u32 << o);
            noise(
                seed,
                x / cell + (bits >> 32) as f64 / TWO_POW_32,
                z / cell + (bits & u64::from(u32::MAX)) as f64 / TWO_POW_32,
            )
        };
        for i in -50..50 {
            let (x, z) = (f64::from(i) * 7.0, f64::from(i) * -3.0);
            let expected = (value(0, x, z)
                + roughness * value(1, x, z)
                + roughness * roughness * value(2, x, z))
                / (1.0 + roughness + roughness * roughness);
            let got = fractal.sample(x, z);
            // Room for the order of the operations only.
            assert!((got - expected).abs() < 1e-12, "{x} {z}: {got} {expected}");
        }
    }

    #[test]
    fn numbers_out_of_range_are_brought_into_it() {
        let same = |given: (f64, u8, f64), meant: (f64, u8, f64)| {
            let fractal =
                |(wavelength, octaves, roughness)| Fractal::new(9, wavelength, octaves, roughness);
            let (a, b) = (fractal(given), fractal(meant));
            for i in -20..20 {
                let (x, z) = (f64::from(i) * 0.37, f64::from(i) * -5.3);
                let (a, b) = (a.sample(x, z), b.sample(x, z));
                assert!(b.is_finite());
                assert_eq!(a.to_bits(), b.to_bits(), "{given:?} at {x} {z}");
            }
        };
        for wavelength in [f64::NAN, f64::NEG_INFINITY, -64.0, -0.0, 0.0, 0.999] {
            same((wavelength, 3, 0.5), (1.0, 3, 0.5));
        }
        same((64.0, 0, 0.5), (64.0, 1, 0.5));
        for octaves in [9, u8::MAX] {
            same((64.0, octaves, 0.5), (64.0, 8, 0.5));
        }
        for roughness in [f64::NAN, f64::NEG_INFINITY, -0.5] {
            same((64.0, 3, roughness), (64.0, 3, 0.0));
        }
        for roughness in [1.001, f64::INFINITY] {
            same((64.0, 3, roughness), (64.0, 3, 1.0));
        }
        // All of them at once.
        same((f64::NAN, 0, f64::NAN), (1.0, 1, 0.0));
    }

    #[test]
    fn an_endless_wavelength_gives_one_value_everywhere() {
        let flat = Fractal::new(9, f64::INFINITY, 4, 0.5);
        let value = flat.sample(0.0, 0.0);
        assert!((-1.0..=1.0).contains(&value));
        assert_eq!(value.to_bits(), flat.sample(-3.0e9, 1.0e15).to_bits());
    }

    #[test]
    fn without_roughness_only_the_first_octave_counts() {
        let one = Fractal::new(5, 64.0, 1, 0.0);
        let eight = Fractal::new(5, 64.0, 8, 0.0);
        for i in -50..50 {
            let (x, z) = (f64::from(i) * 7.0, f64::from(i) * -3.0);
            assert_eq!(one.sample(x, z).to_bits(), eight.sample(x, z).to_bits());
        }
    }
}
