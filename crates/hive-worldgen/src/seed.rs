//! How seeds follow from the world's seed, a stage's name and a chunk's
//! position (ADR 0019). Integer arithmetic only, so every platform agrees.
//! Changing anything here changes every generated world.

use hive_world::ChunkPos;

/// The `SplitMix64` generator's first output from the state `x`: a bijection on
/// `u64` that spreads nearby inputs apart. The constants are those of the
/// reference implementation (Steele, Lea and Flood; Vigna's `splitmix64.c`).
pub(crate) const fn mix(x: u64) -> u64 {
    let mut z = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// The 64-bit FNV-1a hash of `name`'s bytes, with the offset basis and prime
/// of the FNV specification.
const fn fnv1a(name: &str) -> u64 {
    let bytes = name.as_bytes();
    let mut hash = 0xCBF2_9CE4_8422_2325_u64;
    let mut i = 0;
    while i < bytes.len() {
        hash = (hash ^ bytes[i] as u64).wrapping_mul(0x0000_0100_0000_01B3);
        i += 1;
    }
    hash
}

/// The seed of the stage called `name` in the world of seed `world_seed`.
pub(crate) const fn stage_seed(world_seed: u64, name: &str) -> u64 {
    mix(world_seed ^ fnv1a(name))
}

/// The seed of one chunk for a stage: the axes are mixed in one after
/// another, so that positions with the same coordinates on other axes differ.
pub(crate) fn chunk_seed(stage_seed: u64, pos: ChunkPos) -> u64 {
    // Sign-extended: -1 is all ones.
    let bits = |axis: i32| i64::from(axis).cast_unsigned();
    let x = mix(stage_seed ^ bits(pos.x()));
    let y = mix(x ^ bits(pos.y()));
    mix(y ^ bits(pos.z()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pos(x: i32, y: i32, z: i32) -> ChunkPos {
        ChunkPos::new(x, y, z).expect("in range")
    }

    #[test]
    fn mix_is_splitmix64() {
        assert_eq!(mix(0), 0xE220_A839_7B1D_CDAF);
        // The reference implementation's outputs for the seed 1234567: its
        // state grows by the golden ratio's constant between outputs.
        let golden = 0x9E37_79B9_7F4A_7C15_u64;
        let expected = [
            6_457_827_717_110_365_317,
            3_203_168_211_198_807_973,
            9_817_491_932_198_370_423,
        ];
        let mut state = 1_234_567_u64;
        for output in expected {
            assert_eq!(mix(state), output);
            state = state.wrapping_add(golden);
        }
    }

    #[test]
    fn fnv1a_gives_the_published_hashes() {
        assert_eq!(fnv1a(""), 0xCBF2_9CE4_8422_2325);
        assert_eq!(fnv1a("a"), 0xAF63_DC4C_8601_EC8C);
        assert_eq!(fnv1a("foobar"), 0x8594_4171_F739_67E8);
    }

    /// Values computed apart from this code, so that a change of how the seeds
    /// are derived fails here: it changes every world.
    #[test]
    fn the_derivation_is_pinned() {
        let stage = stage_seed(7, "hive:terrain");
        assert_eq!(stage, 0x1563_0EA1_B8EF_5D29);
        assert_eq!(chunk_seed(stage, pos(-1, 2, -3)), 0x0A17_1FC3_F589_4849);
    }

    #[test]
    fn stage_seeds_differ_by_world_and_name() {
        let seed = stage_seed(1, "test:a");
        assert_ne!(seed, stage_seed(2, "test:a"));
        assert_ne!(seed, stage_seed(1, "test:b"));
    }

    #[test]
    fn chunk_seeds_differ_by_stage_and_each_axis() {
        let seed = chunk_seed(1, pos(0, 0, 0));
        assert_ne!(seed, chunk_seed(2, pos(0, 0, 0)));
        let others = [
            pos(1, 0, 0),
            pos(0, 1, 0),
            pos(0, 0, 1),
            pos(-1, 0, 0),
            pos(0, -1, 0),
            pos(0, 0, -1),
        ];
        let mut seeds = vec![seed];
        for other in others {
            let next = chunk_seed(1, other);
            assert!(!seeds.contains(&next), "{other:?}");
            seeds.push(next);
        }
    }
}
