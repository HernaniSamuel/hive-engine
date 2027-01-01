//! How a chunk's seed follows from a stage's and the chunk's position (ADR
//! 0019); a stage's own is [`hive_noise::named_seed`]. Integer arithmetic only,
//! so every platform agrees. Changing anything here changes every generated
//! world.

use hive_noise::mix;
use hive_world::ChunkPos;

/// The seed of one chunk for a stage: the axes are mixed in one after
/// another, so that positions with the same coordinates on other axes differ.
pub(crate) fn chunk_seed(stage_seed: u64, pos: ChunkPos) -> u64 {
    // Two's complement: -1 is all ones.
    let bits = |axis: i64| axis.cast_unsigned();
    let x = mix(stage_seed ^ bits(pos.x()));
    let y = mix(x ^ bits(pos.y()));
    mix(y ^ bits(pos.z()))
}

#[cfg(test)]
mod tests {
    use hive_noise::named_seed;

    use super::*;

    fn pos(x: i64, y: i64, z: i64) -> ChunkPos {
        ChunkPos::new(x, y, z).expect("in range")
    }

    /// Values computed apart from this code, so that a change of how the seeds
    /// are derived fails here: it changes every world.
    #[test]
    fn the_derivation_is_pinned() {
        let stage = named_seed(7, "hive:terrain");
        assert_eq!(stage, 0x1563_0EA1_B8EF_5D29);
        assert_eq!(chunk_seed(stage, pos(-1, 2, -3)), 0x0A17_1FC3_F589_4849);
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
