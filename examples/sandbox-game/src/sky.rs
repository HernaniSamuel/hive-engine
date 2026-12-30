//! The sky the game asks the engine for (ADR 0048): a blue one, its clouds
//! drifting in a light wind, and a black hole that bends them around itself.
//! Every value is a setting, asked for again on every tick: in the window and
//! in the scene `sky`, and not while a flight is being recorded, whose red
//! background says so.
//!
//! It shares nothing with the rest of the game, so that it can become a mod of
//! its own. Nothing of it is saved.

use hive_api::math::Vec3;
use hive_api::{Setting, World};

/// Where the scene `sky` sees the terrain from: over the hills, turned to the
/// left and a little up, so that the black hole is in the upper half of the
/// picture and the hills at its bottom (the M19 plan's values).
pub(super) const SCENE_EYE: Vec3 = Vec3::new(0.0, 140.0, 200.0);
/// The yaw of [`SCENE_EYE`]'s view, 25 degrees to the left of −Z: the black
/// hole's heading, so that it is in the middle of the picture.
pub(super) const SCENE_YAW: f32 = 25.0_f32.to_radians();
/// The pitch of [`SCENE_EYE`]'s view, up, in radians.
pub(super) const SCENE_PITCH: f32 = 0.2;

/// What differs from the engine's own sky, which every value left out here
/// takes: the sky itself, a wind, and a black hole in place of the sun, ahead
/// of the start view and up (the M19 plan's values, chosen by eye).
const ASKED: [(Setting, f32); 8] = [
    (Setting::SkyAmount, 1.0),
    // Metres a second: a breeze that shows within seconds.
    (Setting::WindX, 8.0),
    (Setting::WindZ, 3.0),
    // Degrees: the heading is that of the camera's yaw, positive to the left.
    (Setting::BodyHeading, 25.0),
    (Setting::BodyElevation, 28.0),
    (Setting::BodySize, 4.0),
    (Setting::BodyHole, 1.0),
    (Setting::BodyBend, 2.0),
];

/// Whether the game asks for its sky.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Sky {
    /// The turning hue of `present` is the background.
    Flat,
    /// The sky of `ASKED` covers it.
    Asked,
}

impl Sky {
    /// Asks for the sky for one tick. `recording` is whether a flight is being
    /// recorded, when nothing is asked and the red background shows.
    pub(super) fn tick(self, recording: bool, world: &mut World) {
        if self == Self::Flat || recording {
            return;
        }
        // Finite numbers, so the batch cannot be refused.
        let asked = world.set_settings(&ASKED);
        debug_assert!(asked.is_ok(), "{asked:?}");
    }
}

#[cfg(test)]
mod tests {
    use hive::{Button, Camera, Frame, PresentInput, Runner, TickRate};

    use super::*;
    use crate::tests::camera_of;
    use crate::{Opening, Recording, Sandbox, WorldKind, create, options};

    /// Every setting of the sky, as the latest tick left it.
    fn sky(r: &Runner<Sandbox>) -> Vec<(Setting, f32)> {
        Setting::ALL
            .into_iter()
            .skip_while(|&setting| setting != Setting::SkyAmount)
            .map(|setting| (setting, r.world().setting(setting)))
            .collect()
    }

    /// The sky of a game that asks for nothing.
    fn unasked() -> Vec<(Setting, f32)> {
        sky(&Runner::new(
            create(&options(WorldKind::Shapes, Opening::View)),
            TickRate::DEFAULT,
        )
        .unwrap())
    }

    fn ticked(game: Sandbox) -> Runner<Sandbox> {
        let mut r = Runner::new(game, TickRate::DEFAULT).unwrap();
        r.step();
        r
    }

    /// The engine's defaults with `ASKED` over them.
    fn asked() -> Vec<(Setting, f32)> {
        let mut values = unasked();
        for (setting, value) in &mut values {
            if let Some(&(_, asked)) = ASKED.iter().find(|(s, _)| s == setting) {
                *value = asked;
            }
        }
        values
    }

    #[test]
    fn the_window_and_the_sky_opening_ask_for_the_sky_in_every_world() {
        // Each of the eight differs from the default, or asking would not show.
        for (setting, value) in ASKED {
            assert!(!unasked().contains(&(setting, value)), "{setting:?}");
        }
        for world in WorldKind::ALL {
            for opening in Opening::ALL {
                let mut r = ticked(create(&options(world, opening)));
                let want = match opening {
                    Opening::Window | Opening::Sky => asked(),
                    _ => unasked(),
                };
                assert_eq!(sky(&r), want, "{world:?} {opening:?}");
                // On every tick: a setting lasts one.
                r.step();
                assert_eq!(sky(&r), want, "{world:?} {opening:?}");
            }
        }
    }

    #[test]
    fn nothing_is_asked_for_while_a_flight_is_recorded() {
        let game = create(&options(WorldKind::Terrain, Opening::Window))
            .recording_into(Recording::default());
        let mut r = ticked(game);
        assert_eq!(sky(&r), asked());
        let tap = |r: &mut Runner<Sandbox>| {
            r.input_button(Button::R, true, false);
            r.input_button(Button::R, false, false);
            r.step();
        };
        tap(&mut r);
        assert_eq!(sky(&r), unasked());
        r.step();
        assert_eq!(sky(&r), unasked());
        tap(&mut r);
        assert_eq!(sky(&r), asked());
    }

    /// The scene `sky` flies over the terrain, turned to the black hole. The
    /// other worlds keep their start view under the same sky.
    #[test]
    fn the_sky_opening_looks_at_the_black_hole_from_over_the_hills() {
        let camera = |world, opening| -> Camera {
            camera_of(
                &ticked(create(&options(world, opening))),
                0.0,
                hive::math::Vec2::ZERO,
            )
        };
        let seen = camera(WorldKind::Terrain, Opening::Sky);
        assert_eq!(seen.position, SCENE_EYE);
        let (yaw, pitch, _) = seen.rotation.to_euler(hive::math::EulerRot::YXZ);
        assert!((yaw - SCENE_YAW).abs() < 1e-5, "{yaw}");
        assert!((pitch - SCENE_PITCH).abs() < 1e-5, "{pitch}");
        for world in [WorldKind::Shapes, WorldKind::Rooms] {
            let (sky, view) = (camera(world, Opening::Sky), camera(world, Opening::View));
            assert_eq!(
                (sky.position, sky.rotation),
                (view.position, view.rotation),
                "{world:?}"
            );
        }
        // The frame's own color stays the hue: the sky is the engine's.
        let frame = |opening| {
            let r = ticked(create(&options(WorldKind::Shapes, opening)));
            let mut frame = Frame::default();
            r.simulation().present(&PresentInput::default(), &mut frame);
            frame.clear_color
        };
        assert_eq!(frame(Opening::Sky), frame(Opening::View));
    }
}
