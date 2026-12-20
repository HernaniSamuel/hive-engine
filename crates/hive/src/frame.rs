//! What a game hands to presentation each frame.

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

/// What [`Game::present`](crate::Game::present) fills in for one frame.
///
/// The loop resets it to [`Frame::default`] before each call, so a game only
/// sets what it wants to differ from the default.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Frame {
    /// The color the window is cleared to; black by default.
    pub clear_color: Color,
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
