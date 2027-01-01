//! The grids of noise whose hashes are committed, and how one is hashed (ADRs
//! 0019 and 0058).
//!
//! `tests/determinism.rs` checks them on native and
//! `examples/noise_fingerprint.rs` compiles this same file to WebAssembly, so
//! both targets work out the same values and compare against the same hashes.
//! A changed hash breaks a promise to games (ADR 0058) and changes the engine's
//! land: it raises `hive_worldgen::GENERATOR_VERSION` too, and the commit says
//! why.

use hive_noise::{Fractal, named_seed};

/// Samples on each side of a grid.
const SIDE: u32 = 64;

/// One grid of values and the hash it must have.
// The WebAssembly build does not read the name.
#[allow(dead_code)]
pub(crate) struct Case {
    /// Of the case, and of its seed: a hash covers `named_seed` too.
    pub(crate) name: &'static str,
    seed: u64,
    wavelength: f64,
    octaves: u8,
    roughness: f64,
    /// The first sample's `[x, z]`, in blocks.
    origin: [f64; 2],
    /// From one sample to the next, on each axis.
    step: [f64; 2],
    pub(crate) expected: u64,
}

impl Case {
    /// The values of the case's grid, x fastest.
    pub(crate) fn values(&self) -> impl Iterator<Item = f64> {
        let fractal = Fractal::new(
            named_seed(self.seed, self.name),
            self.wavelength,
            self.octaves,
            self.roughness,
        );
        let ([x, z], [dx, dz]) = (self.origin, self.step);
        (0..SIDE).flat_map(move |j| {
            let fractal = fractal.clone();
            (0..SIDE).map(move |i| fractal.sample(x + f64::from(i) * dx, z + f64::from(j) * dz))
        })
    }

    /// FNV-1a, 64 bits, over the bits of every value, little-endian. Written
    /// here because it must not change with anything in the crate under test.
    pub(crate) fn hash(&self) -> u64 {
        self.values()
            .flat_map(|value| value.to_bits().to_le_bytes())
            .fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
            })
    }
}

/// Every case, in the order the WebAssembly check numbers them.
pub(crate) const CASES: &[Case] = &[
    // The sandbox's hills, block by block, over the origin.
    Case {
        name: "hills",
        seed: 7,
        wavelength: 160.0,
        octaves: 5,
        roughness: 0.5,
        origin: [-32.0, -32.0],
        step: [1.0, 1.0],
        expected: 0x2332_e6ca_4b90_358a,
    },
    // One octave alone, several cells of both signs.
    Case {
        name: "one octave",
        seed: 7,
        wavelength: 16.0,
        octaves: 1,
        roughness: 0.0,
        origin: [-50.0, -50.0],
        step: [1.5, 1.5],
        expected: 0x78ad_7494_95e0_546a,
    },
    // Every octave, numbers that are not exact in binary, between blocks.
    Case {
        name: "rugged",
        seed: u64::MAX,
        wavelength: 97.3,
        octaves: 8,
        roughness: 0.7,
        origin: [-1234.56, 789.1],
        step: [0.37, 3.3],
        expected: 0x35ae_d0f9_759b_2232,
    },
    // The shortest wavelength and full strength: each step crosses cells.
    Case {
        name: "finest",
        seed: 1,
        wavelength: 1.0,
        octaves: 8,
        roughness: 1.0,
        origin: [0.3, -7.7],
        step: [0.13, 0.17],
        expected: 0x45e6_26d9_973f_0588,
    },
    // Far out, where an `f64` still holds every block.
    Case {
        name: "far",
        seed: 7,
        wavelength: 260.0,
        octaves: 4,
        roughness: 0.5,
        origin: [-4_503_599_627_370_496.0, 1.0e12],
        step: [1.0, 7.0],
        expected: 0x7b81_71a4_1b5e_ae40,
    },
    // The world's end on x, where the finest octaves' cells pass an `i64` and
    // stop at its last one.
    Case {
        name: "end of the world",
        seed: 7,
        wavelength: 1.0,
        octaves: 3,
        roughness: 0.9,
        origin: [9_223_372_036_854_775_807.0, -5.0],
        step: [0.0, 0.11],
        expected: 0x229e_3863_a697_6525,
    },
];
