//! Helpers the GPU tests of this crate share.

use std::sync::{Mutex, PoisonError};

use glam::{Quat, Vec3};

use crate::{Offscreen, RenderError, Scene, SceneCamera};

/// Held while a test creates its device. Creating many wgpu instances at once
/// (one per test thread, 16 on a typical desktop) intermittently deadlocks in
/// the graphics stack on the machine this was found on (every test thread stuck
/// before its first frame), so creation is serialized; running the tests is not.
static DEVICE_CREATION: Mutex<()> = Mutex::new(());

/// [`Offscreen::new`], one device creation at a time (see
/// [`DEVICE_CREATION`]). For tests of the error cases.
pub(crate) fn try_offscreen(width: u32, height: u32) -> Result<Offscreen, RenderError> {
    let _one_at_a_time = DEVICE_CREATION
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    pollster::block_on(Offscreen::new(width, height))
}

/// The linear value of an sRGB channel in 0..=1 (IEC 61966-2-1); the same
/// curve as `hive::Color::from_srgb`, repeated here because this crate cannot
/// depend on `hive`.
pub(crate) fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// An offscreen target. With no adapter at all, default or fallback, the test
/// fails naming it, instead of passing without testing anything.
pub(crate) fn offscreen(width: u32, height: u32) -> Offscreen {
    try_offscreen(width, height).unwrap_or_else(|e| {
        panic!(
            "GPU tests need a graphics adapter, or a software one (WARP on \
             Windows, lavapipe on Linux): {e}"
        )
    })
}

/// The target's pixels, RGBA, rows top to bottom.
pub(crate) fn read(target: &Offscreen) -> Vec<u8> {
    pollster::block_on(target.read_rgba8()).expect("readback")
}

/// The bytes of `Color::from_srgb(0.2, 0.4, 0.6)`.
pub(crate) const CLEAR_BYTES: [u8; 4] = [51, 102, 153, 255];

/// The linear clear color whose sRGB bytes are [`CLEAR_BYTES`].
pub(crate) fn clear_color() -> [f32; 3] {
    [0.2, 0.4, 0.6].map(srgb_to_linear)
}

/// Every pixel of `rgba` is within `tolerance` of `expected`, per channel.
pub(crate) fn assert_all_pixels_near(rgba: &[u8], expected: [u8; 4], tolerance: u8) {
    for (i, pixel) in rgba.chunks_exact(4).enumerate() {
        for (channel, (&got, &want)) in pixel.iter().zip(&expected).enumerate() {
            assert!(
                got.abs_diff(want) <= tolerance,
                "pixel {i}, channel {channel}: got {got}, expected {want} +-{tolerance}"
            );
        }
    }
}

/// The sRGB byte of a linear channel in 0..=1 (the inverse of
/// [`srgb_to_linear`], rounded), what the sRGB view of the target stores.
pub(crate) fn linear_to_srgb_byte(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let encoded = if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (encoded * 255.0).round() as u8
}

/// A camera at the origin looking along −Z, 70 degrees of vertical field of
/// view (what `hive::Camera::default` is).
pub(crate) fn origin_camera() -> SceneCamera {
    SceneCamera {
        position: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        fov_y: 70.0_f32.to_radians(),
    }
}

/// A scene of nothing but the clear color, seen from [`origin_camera`].
pub(crate) fn clear_scene(clear: [f32; 3]) -> Scene<'static> {
    Scene {
        clear,
        camera: origin_camera(),
        cubes: &[],
    }
}
