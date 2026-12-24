//! What the surroundings of the listener do to sound, estimated from how far
//! off the blocks are in every direction.
//!
//! The rays are the caller's: this crate knows no world.

use glam::Vec3;

use crate::voices::RoomSound;

/// How many directions are looked at, spread evenly over the sphere.
const DIRECTIONS: usize = 32;

/// How many of them one [`Room::probe`] looks at again: all of them in 8
/// frames.
const PER_PROBE: usize = 4;

/// The wet level of a closed room. This and the four constants below are
/// starting points of the plan of M10a, tuned by ear.
const MAX_WET: f32 = 0.5;

/// The fraction of directions that meet a block above which there is reverb:
/// in the open the ground alone gives about half.
const OPEN_FRACTION: f32 = 0.55;

/// How much above [`OPEN_FRACTION`] the fraction is for the whole wet level.
const CLOSING_FRACTION: f32 = 0.4;

/// The seconds of decay per metre of mean distance, which stands for the volume
/// over the surface of Sabine's formula.
const SECONDS_PER_METRE: f32 = 0.2;

/// The shortest and longest decay times, in seconds.
pub(crate) const MIN_DECAY: f32 = 0.3;
pub(crate) const MAX_DECAY: f32 = 3.0;

/// The distances to the blocks around the listener, as last seen.
#[derive(Clone, Copy, Debug, Default)]
pub struct Room {
    /// By direction, the distance to a block within [`Room::REACH`], or `None`
    /// for none, which a direction not looked at yet is too.
    hits: [Option<f32>; DIRECTIONS],
    /// The next direction to look at.
    next: usize,
}

impl Room {
    /// The distance, in blocks (metres), up to which a block counts: a ray
    /// need not go farther.
    pub const REACH: f32 = 32.0;

    /// Looks at the next 4 of the 32 directions; call it once a frame. `cast`
    /// gets a unit direction of the world and gives the distance from the
    /// listener to the first block that way, if any. A distance beyond
    /// [`Room::REACH`], negative or not finite counts as none.
    pub fn probe(&mut self, mut cast: impl FnMut(Vec3) -> Option<f32>) {
        for _ in 0..PER_PROBE {
            let hit = cast(direction(self.next))
                .filter(|distance| (0.0..=Self::REACH).contains(distance));
            if let Some(slot) = self.hits.get_mut(self.next) {
                *slot = hit;
            }
            self.next = (self.next + 1) % DIRECTIONS;
        }
    }

    /// The reverb of the surroundings: none in the open, and longer the larger
    /// the room.
    pub fn sound(&self) -> RoomSound {
        let (count, total) = self
            .hits
            .iter()
            .flatten()
            .fold((0_u16, 0.0), |(count, total), distance| {
                (count + 1, total + distance)
            });
        if count == 0 {
            return RoomSound {
                wet: 0.0,
                decay: MIN_DECAY,
            };
        }
        let fraction = f32::from(count) / DIRECTIONS as f32;
        let closed = ((fraction - OPEN_FRACTION) / CLOSING_FRACTION).clamp(0.0, 1.0);
        let mean = total / f32::from(count);
        RoomSound {
            wet: MAX_WET * closed,
            decay: (SECONDS_PER_METRE * mean).clamp(MIN_DECAY, MAX_DECAY),
        }
    }
}

/// The direction `index` of a Fibonacci lattice: equal steps of height, each
/// turned by the golden angle, which spreads the points evenly on the sphere.
fn direction(index: usize) -> Vec3 {
    let golden_angle = std::f32::consts::PI * (3.0 - 5f32.sqrt());
    let y = 1.0 - (2 * index + 1) as f32 / DIRECTIONS as f32;
    let radius = (1.0 - y * y).sqrt();
    let (sin, cos) = (golden_angle * index as f32).sin_cos();
    Vec3::new(radius * cos, y, radius * sin)
}

#[cfg(test)]
mod tests {
    // The wet levels and decay times compared exactly are constants.
    #![allow(clippy::float_cmp)]

    use super::*;

    /// A room after looking everywhere.
    fn probed(mut cast: impl FnMut(Vec3) -> Option<f32>) -> RoomSound {
        let mut room = Room::default();
        for _ in 0..DIRECTIONS / PER_PROBE {
            room.probe(&mut cast);
        }
        room.sound()
    }

    /// The distance to the walls of a cube of side `2 half` from its centre.
    fn cube(half: f32) -> impl FnMut(Vec3) -> Option<f32> {
        move |direction| Some(half / direction.abs().max_element())
    }

    #[test]
    fn the_directions_are_units_spread_over_the_sphere() {
        let mut sum = Vec3::ZERO;
        for i in 0..DIRECTIONS {
            assert!((direction(i).length() - 1.0).abs() < 1e-6);
            sum += direction(i);
        }
        assert!(sum.length() < 2.0, "{sum}");
    }

    #[test]
    fn eight_probes_refresh_every_direction() {
        let mut room = Room::default();
        let mut asked: Vec<Vec3> = Vec::new();
        for _ in 0..8 {
            room.probe(|direction| {
                asked.push(direction);
                Some(5.0)
            });
        }
        assert_eq!(asked.len(), 32);
        for i in 0..DIRECTIONS {
            assert!(asked.contains(&direction(i)));
        }
        assert_eq!(room.sound().wet, 0.5);
        // And the next 8 forget what was there.
        for _ in 0..8 {
            room.probe(|_| None);
        }
        assert_eq!(room.sound().wet, 0.0);
    }

    #[test]
    fn a_closed_box_is_wet_and_a_larger_one_decays_longer() {
        let small = probed(cube(3.0));
        let large = probed(cube(10.0));
        assert_eq!((small.wet, large.wet), (0.5, 0.5));
        assert!(large.decay > 2.0 * small.decay, "{small:?} {large:?}");
        assert_eq!(probed(cube(0.1)).decay, MIN_DECAY);
        assert_eq!(probed(|_| Some(Room::REACH)).decay, MAX_DECAY);
    }

    #[test]
    fn a_flat_floor_and_an_open_sky_are_dry() {
        // The eyes of a player over flat ground.
        let floor = probed(|direction| (direction.y < 0.0).then(|| 1.6 / -direction.y));
        assert_eq!(floor.wet, 0.0);
        for sound in [
            probed(|_| None),
            probed(|_| Some(Room::REACH + 0.1)),
            probed(|_| Some(f32::NAN)),
            probed(|_| Some(-1.0)),
            Room::default().sound(),
        ] {
            assert_eq!((sound.wet, sound.decay), (0.0, MIN_DECAY));
        }
    }
}
