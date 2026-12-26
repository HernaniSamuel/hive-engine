//! The sandbox's two rooms: closed boxes of the same size, one of brick and one
//! of dirt, joined by a corridor, to hear how the material around changes a
//! sound. This module only lists the blocks and says where the player starts;
//! the game in `lib.rs` declares the blocks and writes them on its first tick.
//!
//! All ranges are half-open, in blocks. A solid box, x 0..25, y 0..7,
//! z 0..11, of brick where x < 13 and of dirt beyond, from which are taken:
//!
//! - the brick room, x 1..10, y 1..6, z 1..10;
//! - the dirt room, the same from x 15;
//! - the corridor, x 10..15, y 1..4, z 1..3: in a corner of each room, so that
//!   no ray along an axis from the middle of a room goes through it.

use std::ops::Range;

use hive_api::math::Vec3;
use hive_api::{BlockId, WorldPos};

use super::Blocks;

/// Where the player's feet start: on the floor in the middle of the brick room.
pub(super) const FEET: Vec3 = Vec3::new(5.5, 1.0, 5.5);

/// The solid box's sides.
const SIZE: (i64, i64, i64) = (25, 7, 11);

/// The first x of dirt: the middle of the corridor's length, within the wall
/// that parts the rooms.
const DIRT_FROM: i64 = 13;

/// What is taken from the box, as x, y and z ranges: the brick room, the dirt
/// room and the corridor.
const HOLLOWS: [(Range<i64>, Range<i64>, Range<i64>); 3] = [
    (1..10, 1..6, 1..10),
    (15..24, 1..6, 1..10),
    (10..15, 1..4, 1..3),
];

/// Every solid block of the rooms, each once, with the block it is. The rest of
/// the world is the air it starts with.
pub(super) fn rooms(blocks: Blocks) -> Vec<(WorldPos, BlockId)> {
    let (width, height, depth) = SIZE;
    let mut edits = Vec::new();
    for x in 0..width {
        let material = if x < DIRT_FROM {
            blocks.brick
        } else {
            blocks.dirt
        };
        for y in 0..height {
            for z in 0..depth {
                let hollow = HOLLOWS
                    .iter()
                    .any(|(xs, ys, zs)| xs.contains(&x) && ys.contains(&y) && zs.contains(&z));
                if !hollow {
                    edits.push((WorldPos::new(x, y, z), material));
                }
            }
        }
    }
    edits
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use hive::{Button, Runner, TickRate};

    use super::*;
    use crate::{Mode, Opening, Sandbox, WorldKind, create, options};

    /// The game of the rooms as the window starts it, after its first tick.
    fn in_window() -> Runner<Sandbox> {
        let game = create(&options(WorldKind::Rooms, Opening::Window));
        let mut r = Runner::new(game, TickRate::DEFAULT).unwrap();
        r.step();
        r
    }

    /// The air that can be reached from the start is the two rooms and the
    /// corridor and nothing else, so they are closed but for it. Every block a
    /// room's air touches is of the room's material.
    #[test]
    fn the_rooms_are_closed_but_for_the_corridor_and_of_one_material_each() {
        let r = in_window();
        let blocks = r.simulation().game().blocks.unwrap();
        let brick_room = (1..10, 1..6, 1..10);
        let dirt_room = (15..24, 1..6, 1..10);
        let corridor = (10..15, 1..4, 1..3);
        let within = |(xs, ys, zs): &(Range<i64>, Range<i64>, Range<i64>), p: (i64, i64, i64)| {
            xs.contains(&p.0) && ys.contains(&p.1) && zs.contains(&p.2)
        };
        let neighbours = |(x, y, z): (i64, i64, i64)| {
            [
                (x - 1, y, z),
                (x + 1, y, z),
                (x, y - 1, z),
                (x, y + 1, z),
                (x, y, z - 1),
                (x, y, z + 1),
            ]
        };
        let block = |(x, y, z)| r.world().block(WorldPos::new(x, y, z));

        let start = (5, 1, 5);
        let mut air = BTreeSet::from([start]);
        let mut left = vec![start];
        while let Some(from) = left.pop() {
            for next in neighbours(from) {
                if block(next) == BlockId::AIR && air.insert(next) {
                    // A hole would let the fill run off without end.
                    assert!(
                        within(&brick_room, next)
                            || within(&dirt_room, next)
                            || within(&corridor, next),
                        "{next:?} is open"
                    );
                    left.push(next);
                }
            }
        }
        // Both rooms are 9 x 5 x 9, the corridor 5 x 3 x 2.
        assert_eq!(air.len(), 2 * 9 * 5 * 9 + 5 * 3 * 2);

        for (room, material) in [(&brick_room, blocks.brick), (&dirt_room, blocks.dirt)] {
            for &cell in air.iter().filter(|&&cell| within(room, cell)) {
                for next in neighbours(cell) {
                    let found = block(next);
                    assert!(
                        found == BlockId::AIR || found == material,
                        "{next:?} beside {cell:?} is {found:?}"
                    );
                }
            }
        }
    }

    /// From the middle of the brick room to that of the dirt one, on foot: to
    /// the corridor's side of the room, through it and back to the middle.
    #[test]
    fn the_player_walks_from_one_middle_to_the_other() {
        let mut r = in_window();
        let body = |r: &Runner<Sandbox>| r.simulation().game().body.unwrap();
        assert_eq!(r.simulation().game().mode, Mode::Walking);
        assert_eq!((body(&r).position, body(&r).on_ground), (FEET, true));
        // Looking along +X, A goes towards -Z, W along +X and D towards +Z.
        let mut walk = |button: Button, arrived: &dyn Fn(Vec3) -> bool| {
            r.input_button(button, true, false);
            // Far longer than any leg takes at 4.5 m/s.
            for _ in 0..200 {
                r.step();
                if arrived(body(&r).position) {
                    break;
                }
            }
            r.input_button(button, false, false);
            // Comes to a stop.
            for _ in 0..10 {
                r.step();
            }
            let at = body(&r);
            assert!(arrived(at.position) && at.on_ground, "{at:?}");
            at.position
        };
        walk(Button::A, &|p| p.z <= 2.0);
        walk(Button::W, &|p| p.x >= 19.5);
        let end = walk(Button::D, &|p| p.z >= 5.5);
        assert!(
            (end.x - 19.5).abs() < 1.0 && (end.z - 5.5).abs() < 1.0,
            "{end}"
        );
        assert_eq!(end.y.to_bits(), 1.0_f32.to_bits());
    }
}
