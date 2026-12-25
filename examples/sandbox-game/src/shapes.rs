//! The sandbox's test shapes, which fill the one chunk (0, 0, 0) of its world:
//! a checkerboard floor, a staircase and a sphere. This module only lists the
//! blocks; the game in `lib.rs` declares them and writes them on its first
//! tick.

use hive_api::{BlockId, WorldPos};

use super::Blocks;

/// The sphere's centre, doubled: the block corner (20, 12, 20). Everything is
/// doubled so that a block's middle (`2x + 1`), the centre and the radius are
/// all integers.
const SPHERE_CENTRE_X2: (i64, i64, i64) = (40, 24, 40);

/// The sphere's radius, doubled: 8 blocks.
const SPHERE_RADIUS_X2: i64 = 16;

/// Every block of the test shapes, in the order of the fill, each with the
/// block it is. All in integer math, every range half-open:
///
/// - the floor, at y = 0 over x and z in 0..32: stone where `x + z` is even,
///   dirt elsewhere;
/// - the stairs, 8 steps: step `i` (0..8) fills x in `2 + 2i..4 + 2i`, z in
///   2..8 and y in `1..i + 2`;
/// - the sphere, radius 8 around the block corner (20, 12, 20): the blocks with
///   `(2x + 1 - 40)² + (2y + 1 - 24)² + (2z + 1 - 40)² <= 16²`, which span x
///   and z in 12..28 and y in 4..20, clear of the floor and the stairs (the
///   stairs end at z = 8, the sphere starts at z = 12).
pub(super) fn shapes(blocks: Blocks) -> Vec<(WorldPos, BlockId)> {
    let mut edits = Vec::new();
    for x in 0..32 {
        for z in 0..32 {
            let floor = if (x + z) % 2 == 0 {
                blocks.stone
            } else {
                blocks.dirt
            };
            edits.push((WorldPos::new(x, 0, z), floor));
        }
    }
    for step in 0..8 {
        for x in 2 + 2 * step..4 + 2 * step {
            for z in 2..8 {
                for y in 1..step + 2 {
                    edits.push((WorldPos::new(x, y, z), blocks.brick));
                }
            }
        }
    }
    let (cx, cy, cz) = SPHERE_CENTRE_X2;
    for x in 12..28 {
        for y in 4..20 {
            for z in 12..28 {
                let (dx, dy, dz) = (2 * x + 1 - cx, 2 * y + 1 - cy, 2 * z + 1 - cz);
                if dx * dx + dy * dy + dz * dz <= SPHERE_RADIUS_X2 * SPHERE_RADIUS_X2 {
                    edits.push((WorldPos::new(x, y, z), blocks.grass));
                }
            }
        }
    }
    edits
}

#[cfg(test)]
mod tests {
    use hive::Runner;

    use super::*;
    use crate::Sandbox;
    use crate::tests::runner;

    /// The world before the first tick is empty and after it holds the shapes:
    /// the checkerboard, the top of the stairs and the sphere's extremes, with
    /// air just outside each.
    #[test]
    fn the_first_tick_fills_the_chunk_with_the_shapes() {
        let mut r = runner(30);
        let blocks = r.simulation().game().blocks.unwrap();
        let at = |r: &Runner<Sandbox>, x, y, z| r.world().block(WorldPos::new(x, y, z));
        assert_eq!(at(&r, 0, 0, 0), BlockId::AIR);
        r.step();
        for ((x, y, z), want) in [
            // The floor alternates with x + z, up to the far corner.
            ((0, 0, 0), blocks.stone),
            ((1, 0, 0), blocks.dirt),
            ((0, 0, 1), blocks.dirt),
            ((31, 0, 31), blocks.stone),
            ((31, 0, 30), blocks.dirt),
            ((0, 1, 0), BlockId::AIR),
            // The stairs: step 7 is the highest, at x 16..18.
            ((16, 8, 2), blocks.brick),
            ((16, 9, 2), BlockId::AIR),
            ((2, 1, 2), blocks.brick),
            ((2, 2, 2), BlockId::AIR),
            ((17, 8, 7), blocks.brick),
            ((16, 8, 8), BlockId::AIR),
            // The sphere, from its top to its bottom.
            ((20, 12, 20), blocks.grass),
            ((20, 19, 20), blocks.grass),
            ((20, 20, 20), BlockId::AIR),
            ((20, 4, 20), blocks.grass),
            ((20, 3, 20), BlockId::AIR),
            ((12, 12, 20), blocks.grass),
            ((11, 12, 20), BlockId::AIR),
            // A corner of the sphere's bounding box is outside the sphere.
            ((12, 4, 12), BlockId::AIR),
        ] {
            assert_eq!(at(&r, x, y, z), want, "({x}, {y}, {z})");
        }
    }

    /// The fill is one chunk: nothing is written outside (0, 0, 0), and no
    /// position is written twice, so the shapes do not overlap.
    #[test]
    fn the_shapes_stay_in_the_chunk_and_do_not_overlap() {
        let r = runner(30);
        let blocks = r.simulation().game().blocks.unwrap();
        let edits = shapes(blocks);
        let mut seen = std::collections::BTreeSet::new();
        for (pos, _) in &edits {
            assert!(
                (0..32).contains(&pos.x) && (0..32).contains(&pos.y) && (0..32).contains(&pos.z),
                "{pos:?}"
            );
            assert!(seen.insert((pos.x, pos.y, pos.z)), "{pos:?} written twice");
        }
        // The floor is 32 x 32, half of each; the stairs are 8 steps of 2 x 6
        // columns, 1 to 8 blocks high; a sphere of radius 8 has about
        // 4/3 * pi * 8^3 = 2145 blocks.
        let count = |block: BlockId| edits.iter().filter(|(_, id)| *id == block).count();
        assert_eq!((count(blocks.stone), count(blocks.dirt)), (512, 512));
        assert_eq!(count(blocks.brick), 2 * 6 * (1..=8).sum::<usize>());
        assert!(
            (2000..2300).contains(&count(blocks.grass)),
            "{}",
            count(blocks.grass)
        );
    }
}
