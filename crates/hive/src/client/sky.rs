//! The sky the client draws (ADR 0048): the panel's group `sky`, whose sliders
//! are the settings of the sky, the [`SceneSky`] and [`SceneLight`] they say,
//! and how far the wind has moved the clouds.
//!
//! The values come from [`Tuning`](super::tuning::Tuning), which glides what a
//! game asks for between two ticks; nothing here knows of ticks but the time
//! [`CloudDrift::advance`] is given.

use hive_diagnostics::{Settings, SettingsVisitor, Slider};
use hive_render::{SceneBody, SceneClouds, SceneLight, SceneSky};

use super::tuning::place;
use crate::math::Vec3;
use crate::{Color, Setting};

/// The height of the body's sine at which the light is full; as far below the
/// horizon it is off, and it is smooth between (ADR 0048, the M19 plan).
const TWILIGHT: f32 = 0.1;

/// A blend of the fixed direction and the body's shorter than this has no way
/// of its own: the fixed one is taken (the renderer's own limit for a
/// direction).
const SHORTEST_LIGHT: f32 = 1e-3;

/// The group `sky` of the debug panel: the settings of the sky (those whose
/// slider [`place`] puts in it), which a game may ask for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct SkySettings {
    /// One value per [`Setting`], at its place in [`Setting::ALL`]; those of
    /// the other groups stay as they start.
    values: [f32; Setting::ALL.len()],
}

impl Default for SkySettings {
    fn default() -> Self {
        Self {
            values: Setting::ALL.map(Setting::default_value),
        }
    }
}

impl SkySettings {
    /// The group's name.
    pub(super) const NAME: &'static str = "sky";

    fn get(&self, setting: Setting) -> f32 {
        self.values[setting as usize]
    }

    /// The linear color of three settings, which are its sRGB channels.
    fn color(&self, [red, green, blue]: [Setting; 3]) -> [f32; 3] {
        let color = Color::from_srgb(self.get(red), self.get(green), self.get(blue));
        [color.r, color.g, color.b]
    }

    /// The direction towards the body, unit: heading 0 is -Z and positive
    /// turns left, as the sandbox's yaw.
    fn body_direction(&self) -> Vec3 {
        let heading = self.get(Setting::BodyHeading).to_radians();
        let elevation = self.get(Setting::BodyElevation).to_radians();
        let flat = elevation.cos();
        Vec3::new(
            -heading.sin() * flat,
            elevation.sin(),
            -heading.cos() * flat,
        )
    }

    /// The sky to draw, the clouds moved `drift` cells; `None` while `amount`
    /// is 0.
    pub(super) fn scene_sky(&self, drift: [f64; 2]) -> Option<SceneSky> {
        let amount = self.get(Setting::SkyAmount);
        if amount <= 0.0 {
            return None;
        }
        let grey = self.get(Setting::CloudBrightness);
        Some(SceneSky {
            amount,
            horizon: self.color([
                Setting::HorizonRed,
                Setting::HorizonGreen,
                Setting::HorizonBlue,
            ]),
            zenith: self.color([
                Setting::ZenithRed,
                Setting::ZenithGreen,
                Setting::ZenithBlue,
            ]),
            clouds: SceneClouds {
                cover: self.get(Setting::CloudCover),
                height: self.get(Setting::CloudHeight),
                size: self.get(Setting::CloudSize),
                brightness: Color::from_srgb(grey, grey, grey).r,
                drift,
            },
            body: SceneBody {
                direction: self.body_direction().to_array(),
                radius: self.get(Setting::BodySize).to_radians(),
                color: self.color([Setting::BodyRed, Setting::BodyGreen, Setting::BodyBlue]),
                hole: self.get(Setting::BodyHole),
                bend: self.get(Setting::BodyBend),
            },
        })
    }

    /// The light on the blocks: the fixed one without a sky, going to the
    /// body's direction by `amount`, and weaker in the same measure as the
    /// body sets.
    pub(super) fn light(&self) -> SceneLight {
        let fixed = SceneLight::default();
        let amount = self.get(Setting::SkyAmount);
        // Exactly the fixed light, not one that rounding moved.
        if amount <= 0.0 {
            return fixed;
        }
        let body = self.body_direction();
        let from = Vec3::from_array(fixed.direction);
        let blend = from.lerp(body, amount);
        let direction = if blend.length() < SHORTEST_LIGHT {
            from
        } else {
            blend.normalize()
        };
        // The y of a unit direction is the sine of its elevation.
        let up = ((body.y + TWILIGHT) / (2.0 * TWILIGHT)).clamp(0.0, 1.0);
        let day = up * up * (3.0 - 2.0 * up);
        SceneLight {
            direction: direction.to_array(),
            strength: 1.0 + (day - 1.0) * amount,
        }
    }
}

impl Settings for SkySettings {
    fn name(&self) -> &'static str {
        Self::NAME
    }

    fn visit(&mut self, visitor: &mut dyn SettingsVisitor) {
        for setting in Setting::ALL {
            let (group, label) = place(setting);
            if group == Self::NAME {
                let slider = Slider::new(label, setting.range(), setting.default_value());
                visitor.slider(&slider, &mut self.values[setting as usize]);
            }
        }
    }
}

/// How far the wind has moved the clouds (ADR 0048): presentation, which
/// nothing saves and no tick reads.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct CloudDrift {
    /// Along x and z, in cells of the pattern (blocks over `cloud size`), so
    /// that a change of size does not multiply hours of drift.
    cells: [f64; 2],
    /// The simulation's time of the last [`advance`](Self::advance), in
    /// seconds.
    time: f64,
}

impl CloudDrift {
    /// Adds the wind of `sky` over its cloud size, times the simulation's time
    /// since the last call (from 0 the first time). Called once a frame with
    /// that time, [`Runner::time`](crate::Runner); a time that did not grow
    /// moves nothing.
    pub(super) fn advance(&mut self, sky: &SkySettings, time: f64) {
        let seconds = (time - self.time).max(0.0);
        self.time = time;
        let size = f64::from(sky.get(Setting::CloudSize));
        for (cells, wind) in self.cells.iter_mut().zip([Setting::WindX, Setting::WindZ]) {
            *cells += f64::from(sky.get(wind)) * seconds / size;
        }
    }

    /// How far the clouds have drifted, as [`SceneClouds::drift`] takes it.
    pub(super) fn cells(&self) -> [f64; 2] {
        self.cells
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The settings with each of `values` in place of its default.
    fn sky(values: &[(Setting, f32)]) -> SkySettings {
        let mut sky = SkySettings::default();
        for &(setting, value) in values {
            sky.values[setting as usize] = value;
        }
        sky
    }

    fn bits<T: Copy + Into<f64>, const N: usize>(values: [T; N]) -> [u64; N] {
        values.map(|value| value.into().to_bits())
    }

    fn direction(light: SceneLight) -> Vec3 {
        Vec3::from_array(light.direction)
    }

    #[test]
    fn the_default_body_is_where_the_fixed_light_comes_from() {
        let fixed = SceneLight::default();
        let body = sky(&[(Setting::SkyAmount, 1.0)]);
        assert!(direction(body.light()).abs_diff_eq(direction(fixed), 1e-3));
        assert_eq!(body.light().strength.to_bits(), 1.0_f32.to_bits());
    }

    #[test]
    fn with_no_sky_there_is_the_fixed_light_exactly_and_no_sky() {
        let none = sky(&[
            (Setting::BodyElevation, -90.0),
            (Setting::BodyHeading, 30.0),
        ]);
        assert_eq!(none.light(), SceneLight::default());
        assert_eq!(none.scene_sky([0.0; 2]), None);
    }

    #[test]
    fn the_light_goes_to_the_body_by_the_amount() {
        // Level with the camera, ahead.
        let at = |amount| {
            sky(&[
                (Setting::SkyAmount, amount),
                (Setting::BodyHeading, 0.0),
                (Setting::BodyElevation, 0.0),
            ])
            .light()
        };
        assert!(direction(at(1.0)).abs_diff_eq(Vec3::NEG_Z, 1e-6));
        let fixed = direction(SceneLight::default());
        let half = fixed.lerp(Vec3::NEG_Z, 0.5).normalize();
        assert!(direction(at(0.5)).abs_diff_eq(half, 1e-6));
        // Half the way from 1 to the strength of a body on the horizon, 0.5.
        assert!((at(0.5).strength - 0.75).abs() < 1e-6);
    }

    #[test]
    fn the_light_is_full_above_the_horizon_and_off_below_it() {
        let strength = |elevation: f32| {
            sky(&[
                (Setting::SkyAmount, 1.0),
                (Setting::BodyElevation, elevation),
            ])
            .light()
            .strength
        };
        // Sines 0.17 and -0.17, past the 0.1 of the twilight.
        for above in [10.0, 90.0, 170.0] {
            assert_eq!(strength(above).to_bits(), 1.0_f32.to_bits(), "{above}");
        }
        for below in [-10.0, -90.0, -170.0] {
            assert_eq!(strength(below).to_bits(), 0.0_f32.to_bits(), "{below}");
        }
        assert!((strength(0.0) - 0.5).abs() < 1e-6);
        // A sine of 0.05 is three quarters of the way, so 0.84 smoothed.
        assert!((strength(0.05_f32.asin().to_degrees()) - 0.843_75).abs() < 1e-4);
    }

    #[test]
    fn an_opposite_body_half_way_leaves_the_fixed_direction() {
        let fixed = direction(SceneLight::default());
        let opposite = -fixed;
        let light = sky(&[
            (Setting::SkyAmount, 0.5),
            (
                Setting::BodyHeading,
                (-opposite.x).atan2(-opposite.z).to_degrees(),
            ),
            (Setting::BodyElevation, opposite.y.asin().to_degrees()),
        ])
        .light();
        assert!(direction(light).abs_diff_eq(fixed, 1e-6));
    }

    #[test]
    fn a_heading_turns_left_from_minus_z_and_an_elevation_goes_over_the_top() {
        let at = |heading, elevation| {
            sky(&[
                (Setting::BodyHeading, heading),
                (Setting::BodyElevation, elevation),
            ])
            .body_direction()
        };
        for (heading, elevation, expected) in [
            (0.0, 0.0, Vec3::NEG_Z),
            (90.0, 0.0, Vec3::NEG_X),
            (-90.0, 0.0, Vec3::X),
            (0.0, 90.0, Vec3::Y),
            (0.0, 180.0, Vec3::Z),
            (0.0, -90.0, Vec3::NEG_Y),
        ] {
            let found = at(heading, elevation);
            assert!(found.abs_diff_eq(expected, 1e-6), "{heading} {elevation}");
        }
    }

    #[test]
    fn the_scene_has_the_settings_in_the_renderers_units() {
        let scene = sky(&[
            (Setting::SkyAmount, 0.5),
            (Setting::BodySize, 4.0),
            (Setting::BodyHole, 0.75),
            (Setting::BodyBend, 2.0),
        ])
        .scene_sky([1.5, -2.0])
        .unwrap();
        let linear = |r, g, b| {
            let color = Color::from_srgb(r, g, b);
            [color.r, color.g, color.b]
        };
        assert_eq!(scene.amount.to_bits(), 0.5_f32.to_bits());
        assert_eq!(bits(scene.horizon), bits(linear(0.72, 0.84, 0.95)));
        assert_eq!(bits(scene.zenith), bits(linear(0.16, 0.36, 0.72)));
        assert_eq!(
            scene.clouds,
            SceneClouds {
                cover: 0.4,
                height: 800.0,
                size: 400.0,
                brightness: linear(0.95, 0.95, 0.95)[0],
                drift: [1.5, -2.0],
            }
        );
        assert_eq!(scene.body.radius.to_bits(), 4.0_f32.to_radians().to_bits());
        assert_eq!(bits(scene.body.color), bits(linear(1.0, 0.85, 0.6)));
        assert_eq!(scene.body.hole.to_bits(), 0.75_f32.to_bits());
        assert_eq!(scene.body.bend.to_bits(), 2.0_f32.to_bits());
    }

    /// A wind of (8, -4) over cells of 400 m.
    fn windy(size: f32) -> SkySettings {
        sky(&[
            (Setting::WindX, 8.0),
            (Setting::WindZ, -4.0),
            (Setting::CloudSize, size),
        ])
    }

    fn close(a: [f64; 2], b: [f64; 2]) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-12)
    }

    #[test]
    fn a_constant_wind_drifts_the_same_in_one_frame_or_in_ten() {
        let sky = windy(400.0);
        let mut one = CloudDrift::default();
        one.advance(&sky, 100.0);
        let mut ten = CloudDrift::default();
        for frame in 1..=10 {
            ten.advance(&sky, 10.0 * f64::from(frame));
        }
        assert!(close(one.cells(), [2.0, -1.0]), "{:?}", one.cells());
        assert!(close(ten.cells(), one.cells()), "{:?}", ten.cells());
    }

    #[test]
    fn a_drift_stands_while_the_time_does() {
        let sky = windy(400.0);
        let mut drift = CloudDrift::default();
        drift.advance(&sky, 50.0);
        let before = drift.cells();
        for _ in 0..5 {
            drift.advance(&sky, 50.0);
        }
        assert_eq!(bits(drift.cells()), bits(before));
    }

    #[test]
    fn a_change_of_size_does_not_move_what_has_drifted() {
        let mut drift = CloudDrift::default();
        drift.advance(&windy(400.0), 3600.0);
        let before = drift.cells();
        drift.advance(&windy(50.0), 3600.0);
        assert_eq!(bits(drift.cells()), bits(before));
        // Only the time since is at the new size.
        drift.advance(&windy(50.0), 3601.0);
        let expected = [before[0] + 8.0 / 50.0, before[1] - 4.0 / 50.0];
        assert!(close(drift.cells(), expected), "{:?}", drift.cells());
    }
}
