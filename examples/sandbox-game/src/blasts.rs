//! The orders of the benchmark `blasts`: while the flight flies, a ball of air
//! every 2 s ahead of the camera (ADR 0045), which measures what large edits
//! cost the frames. What they blow and where depends on the flight alone, not
//! on what has loaded, so every run gives the same orders.

use hive_api::math::{Vec3, Vec3Swizzles};
use hive_api::{BlockId, Fill, Over, Shape, WorldPos};

use super::{orientation, terrain};

/// Whether the benchmark's flight gives the orders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Blasts {
    Off,
    On,
}

/// Seconds of flight between two orders, the first as long after the flight
/// starts moving: the M18 plan's, as are the radius and the distance.
const PERIOD_SECONDS: u32 = 2;

/// The radius of the ball, in blocks.
const RADIUS: u32 = 100;

/// How far ahead of the camera, on the level, the middle of the ball is, in
/// blocks.
const AHEAD: f32 = 64.0;

/// The order due on the tick on which the flight has been moving for `moving`
/// ticks of `hz` a second, with the camera at `camera` turned by `yaw`; `None`
/// between orders.
///
/// The ball's middle is at the height of the middle of the hills, whatever the
/// camera's, over the biomes too, where the upper parts of mountains stay above
/// the hole.
pub(super) fn due(moving: u64, hz: u32, camera: Vec3, yaw: f32) -> Option<Fill> {
    let period = u64::from(PERIOD_SECONDS * hz);
    if moving == 0 || !moving.is_multiple_of(period) {
        return None;
    }
    let ahead = camera.xz() + (orientation(yaw, 0.0) * Vec3::NEG_Z).xz() * AHEAD;
    let center = Vec3::new(ahead.x, terrain::BASE_HEIGHT, ahead.y);
    Some(Fill {
        shape: Shape::Ball {
            center: WorldPos::from(center.floor().as_i64vec3()),
            radius: RADIUS,
        },
        block: BlockId::AIR,
        over: Over::Except(vec![BlockId::AIR]),
    })
}

#[cfg(test)]
mod tests {
    use std::f32::consts::FRAC_PI_2;

    use hive::{Runner, TickRate};

    use super::*;
    use crate::flight::HOLD_TICKS;
    use crate::terrain::tests::id_of;
    use crate::{Opening, Sandbox, WorldKind};

    /// The ball due at `moving` ticks of 30 a second, at its middle.
    fn center(moving: u64, camera: Vec3, yaw: f32) -> Option<WorldPos> {
        due(moving, 30, camera, yaw).map(|fill| match fill.shape {
            Shape::Ball { center, radius } => {
                assert_eq!(radius, 100);
                center
            }
            Shape::Box { .. } => panic!("a box"),
        })
    }

    #[test]
    fn an_order_is_due_every_2_seconds_from_2_seconds_on() {
        let due: Vec<u64> = (0..=200)
            .filter(|&moving| center(moving, Vec3::ZERO, 0.0).is_some())
            .collect();
        assert_eq!(due, [60, 120, 180]);
    }

    #[test]
    fn the_ball_is_ahead_on_the_level_at_the_middle_of_the_hills() {
        let camera = Vec3::new(10.5, 200.0, -7.5);
        // Yaw 0 looks along -Z; a quarter turn to the left, along -X.
        assert_eq!(center(60, camera, 0.0), Some(WorldPos::new(10, 64, -72)));
        assert_eq!(
            center(60, camera, FRAC_PI_2),
            Some(WorldPos::new(-54, 64, -8))
        );
        let fill = due(60, 30, camera, 0.0).unwrap();
        assert_eq!(fill.block, BlockId::AIR);
        assert_eq!(fill.over, Over::Except(vec![BlockId::AIR]));
    }

    /// The terrain flying the recorded flight, with the option `blasts` as
    /// given.
    fn flying(blasts: Option<&str>) -> Runner<Sandbox> {
        let mut options = crate::options(WorldKind::Terrain, Opening::Benchmark);
        if let Some(value) = blasts {
            options = options.with("blasts", value);
        }
        Runner::new(crate::create(&options), TickRate::DEFAULT).unwrap()
    }

    /// Every order of a whole run, with the tick it is given on.
    fn orders(blasts: Option<&str>) -> Vec<(u32, Fill)> {
        let mut r = flying(blasts);
        r.input_param(id_of(&r, "sandbox:view_distance"), 4.0);
        // A second past the flight's 60.
        (0..HOLD_TICKS + 61 * 30)
            .filter_map(|tick| {
                r.step();
                let fill = r.simulation().game().flight_blast();
                fill.map(|fill| (tick, fill))
            })
            .collect()
    }

    #[test]
    fn the_orders_fall_on_the_same_ticks_and_places_in_every_run() {
        let first = orders(Some("on"));
        let ticks: Vec<u32> = first.iter().map(|&(tick, _)| tick).collect();
        // The 60 s of the flight hold 29: the 30th would be at its end.
        let want: Vec<u32> = (1..30).map(|order| HOLD_TICKS + 60 * order).collect();
        assert_eq!(ticks, want);
        assert_eq!(orders(Some("on")), first);
        assert_eq!(orders(None), []);
        assert_eq!(orders(Some("off")), []);
    }

    #[test]
    fn the_flight_blows_its_hole_with_blasts_alone() {
        // The block at the middle of the first ball, under the ground.
        let ground = |blasts| {
            let mut r = flying(blasts);
            r.input_param(id_of(&r, "sandbox:view_distance"), 8.0);
            r.input_param(id_of(&r, "sandbox:amplitude"), 0.0);
            let mut middle = None;
            for _ in 0..=HOLD_TICKS + 60 {
                r.step();
                let game = r.simulation().game();
                middle = due(60, 30, game.position, game.yaw).map(|fill| fill.shape);
            }
            r.finish_loading();
            let Some(Shape::Ball { center, .. }) = middle else {
                panic!("no ball");
            };
            r.world().block(WorldPos::new(center.x, 40, center.z))
        };
        assert_eq!(ground(Some("on")), BlockId::AIR);
        assert_ne!(ground(None), BlockId::AIR);
    }
}
