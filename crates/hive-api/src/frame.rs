//! What a game hands to presentation each frame.

use glam::{Mat3, Quat, Vec3};

/// A color in linear RGB, each channel nominally in `0.0..=1.0`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Color {
    /// Red, linear.
    pub r: f32,
    /// Green, linear.
    pub g: f32,
    /// Blue, linear.
    pub b: f32,
}

impl Color {
    /// The linear color of an sRGB color, the encoding of color pickers and
    /// image files (the piecewise curve of IEC 61966-2-1).
    pub fn from_srgb(r: f32, g: f32, b: f32) -> Self {
        fn to_linear(c: f32) -> f32 {
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        Self {
            r: to_linear(r),
            g: to_linear(g),
            b: to_linear(b),
        }
    }
}

/// A viewpoint in the world: where it is, which way it faces, how wide it sees.
///
/// World space is right-handed with +Y up, one unit a metre; a camera with the
/// identity rotation looks along −Z with +X to its right (ADR 0010).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    /// Where the camera is, in world space.
    pub position: Vec3,
    /// Its orientation: the rotation that takes the camera's own axes (−Z
    /// forward, +X right, +Y up) to the world's.
    pub rotation: Quat,
    /// The vertical field of view in radians. The renderer keeps it within
    /// 1 to 179 degrees (see `hive_render::view_projection`).
    pub fov_y: f32,
}

impl Camera {
    /// The vertical field of view of [`Camera::default`]: 70 degrees, in
    /// radians: wide enough to see the ground while looking ahead, not
    /// so wide that the edges stretch.
    pub const DEFAULT_FOV_Y: f32 = 70.0_f32.to_radians();

    /// A camera at `position` looking at `target`, with +Y up and no roll
    /// (the default field of view).
    ///
    /// Looking straight up or down leaves the roll free; the camera's right
    /// is then +X. If `target` is `position` there is no direction, and the
    /// camera looks along −Z.
    pub fn look_at(position: Vec3, target: Vec3) -> Self {
        let forward = (target - position).try_normalize().unwrap_or(Vec3::NEG_Z);
        let right = forward.cross(Vec3::Y).try_normalize().unwrap_or(Vec3::X);
        let up = right.cross(forward);
        Self {
            position,
            // The camera's own axes are right (+X), up (+Y) and back (+Z).
            rotation: Quat::from_mat3(&Mat3::from_cols(right, up, -forward)),
            ..Self::default()
        }
    }

    /// The unit vector the camera looks along, in world space.
    pub fn forward(&self) -> Vec3 {
        self.rotation * Vec3::NEG_Z
    }
}

impl Default for Camera {
    /// At the origin, looking along −Z, with the field of view of
    /// [`Camera::DEFAULT_FOV_Y`].
    fn default() -> Self {
        Self {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            fov_y: Self::DEFAULT_FOV_Y,
        }
    }
}

/// An axis-aligned cube to draw: the one primitive M2 has.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cube {
    /// The middle of the cube, in world space.
    pub center: Vec3,
    /// The length of an edge, in metres.
    pub size: f32,
    /// Its color, linear RGB.
    pub color: Color,
}

/// The block in the middle of the picture, outlined: see [`Frame::target`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Target {
    /// How far from the camera a block can be, in blocks (metres) along the
    /// view: the reach of [`Ray::reach`](crate::Ray::reach).
    pub reach: f32,
    /// The color of the outline, linear RGB.
    pub color: Color,
}

/// What [`Game::present`](crate::Game::present) fills in for one frame.
///
/// The loop calls [`Frame::reset`] before each call, so a game only sets what
/// it wants to differ from the default.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frame {
    /// The color the window is cleared to; black by default.
    pub clear_color: Color,
    /// Where the world is seen from.
    pub camera: Camera,
    /// The cubes to draw; none by default.
    pub cubes: Vec<Cube>,
    /// Outlines the first block that is not air along the middle of the view,
    /// if one is within [`Target::reach`] of [`camera`](Self::camera); none
    /// by default (ADR 0022).
    ///
    /// The engine casts the ray each frame from this camera, with the rules of
    /// [`World::raycast`](crate::World::raycast), so the outline follows the
    /// view with no tick of delay. It is presentation only: what a click
    /// changes is what the game's own ray finds in `tick`.
    pub target: Option<Target>,
    /// The color of a small cross in the middle of the picture; none by
    /// default.
    pub crosshair: Option<Color>,
}

impl Frame {
    /// Restores every field to its default, keeping the allocation of
    /// `cubes` so a game that pushes about the same number of cubes each
    /// frame allocates once.
    pub fn reset(&mut self) {
        // Built from `Frame::default()` rather than field by field, so a field
        // added later is reset without anyone remembering to add it here.
        let mut cubes = std::mem::take(&mut self.cubes);
        cubes.clear();
        *self = Self {
            cubes,
            ..Self::default()
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_close(a: Vec3, b: Vec3) {
        assert!((a - b).length() < 1e-5, "{a} != {b}");
    }

    #[test]
    fn srgb_endpoints_are_unchanged() {
        assert_eq!(Color::from_srgb(0.0, 0.0, 0.0), Color::default());
        let white = Color::from_srgb(1.0, 1.0, 1.0);
        assert!((white.r - 1.0).abs() < 1e-6 && (white.g - 1.0).abs() < 1e-6);
    }

    #[test]
    fn srgb_mid_grey_is_darker_in_linear() {
        // 0.5 sRGB is about 0.2140 linear (standard reference value).
        let c = Color::from_srgb(0.5, 0.5, 0.5);
        assert!((c.r - 0.214_04).abs() < 1e-4);
    }

    #[test]
    fn srgb_dark_end_is_linear_segment() {
        let c = Color::from_srgb(0.04, 0.0, 0.0);
        assert!((c.r - 0.04 / 12.92).abs() < 1e-7);
    }

    #[test]
    fn default_camera_looks_along_negative_z() {
        let camera = Camera::default();
        assert_eq!(camera.position, Vec3::ZERO);
        assert_eq!(camera.rotation, Quat::IDENTITY);
        assert_close(camera.forward(), Vec3::NEG_Z);
        assert!((camera.fov_y.to_degrees() - 70.0).abs() < 1e-4);
    }

    #[test]
    fn look_at_the_origin_from_positive_z_is_the_identity() {
        let camera = Camera::look_at(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO);
        assert!(camera.rotation.angle_between(Quat::IDENTITY) < 1e-5);
        assert_eq!(camera.position, Vec3::new(0.0, 0.0, 5.0));
        assert_eq!(camera.fov_y.to_bits(), Camera::default().fov_y.to_bits());
    }

    #[test]
    fn look_at_faces_the_target_with_no_roll() {
        let from = Vec3::new(2.5, 2.0, 4.0);
        let camera = Camera::look_at(from, Vec3::ZERO);
        assert_close(camera.forward(), (-from).normalize());
        // No roll: the camera's right stays horizontal.
        let right = camera.rotation * Vec3::X;
        assert!(right.y.abs() < 1e-5);
    }

    #[test]
    fn look_at_from_above_looks_down() {
        let camera = Camera::look_at(Vec3::new(0.0, 10.0, 0.0), Vec3::ZERO);
        assert_close(camera.forward(), Vec3::NEG_Y);
        // Straight down leaves the roll free; the right is +X.
        assert_close(camera.rotation * Vec3::X, Vec3::X);
        let camera = Camera::look_at(Vec3::new(0.0, 10.0, 3.0), Vec3::new(0.0, 0.0, 3.0));
        assert_close(camera.forward(), Vec3::NEG_Y);
    }

    #[test]
    fn look_at_straight_up_and_at_itself_are_defined() {
        let camera = Camera::look_at(Vec3::ZERO, Vec3::new(0.0, 4.0, 0.0));
        assert_close(camera.forward(), Vec3::Y);
        let camera = Camera::look_at(Vec3::ONE, Vec3::ONE);
        assert_close(camera.forward(), Vec3::NEG_Z);
    }

    #[test]
    fn reset_restores_every_default_and_keeps_the_capacity() {
        let mut frame = Frame {
            clear_color: Color::from_srgb(0.5, 0.5, 0.5),
            camera: Camera::look_at(Vec3::ONE, Vec3::ZERO),
            cubes: Vec::new(),
            target: Some(Target {
                reach: 8.0,
                color: Color::default(),
            }),
            crosshair: Some(Color::default()),
        };
        let cube = Cube {
            center: Vec3::ONE,
            size: 2.0,
            color: Color::default(),
        };
        frame.cubes.extend([cube; 100]);
        let capacity = frame.cubes.capacity();
        assert!(capacity >= 100);

        frame.reset();
        assert_eq!((frame.target, frame.crosshair), (None, None));
        assert_eq!(frame, Frame::default());
        assert_eq!(frame.cubes.capacity(), capacity);
    }
}
