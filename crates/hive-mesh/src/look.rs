//! How a face is drawn: [`FaceLook`], the color and texture layer of a face as
//! a mesh can hold them (ADR 0042).

use crate::table::NO_TEXTURE;

/// The layer as stored that means "no texture": the largest of its 12 bits, so
/// a mesh holds the layers 0 to 4094. The engine allows 256 today.
const STORED_NO_TEXTURE: u32 = 0xFFF;

/// Where the high 4 bits of the layer lie in the first word, above the bits of
/// the geometry (ADR 0042).
const LAYER_HIGH_SHIFT: u32 = 28;

/// Where the low 8 bits of the layer lie in the second word, above the color.
const LAYER_LOW_SHIFT: u32 = 24;

/// How a face is drawn: the bits of ADR 0042 that are not its geometry.
///
/// The color is encoded as sRGB and rounded to 256 steps a channel, and the
/// texture layer kept in 12 bits. Two faces with equal looks are drawn the
/// same, so a mesher merges by comparing them (ADR 0039).
///
/// The two words are those of a record with its geometry bits all 0: the first
/// holds only the layer's high bits, 28 to 31, the second red, green, blue and
/// the layer's low bits, from bit 0 up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FaceLook([u32; 2]);

impl FaceLook {
    /// Plain magenta, what a block the table does not know is drawn as. Written
    /// out in bits because the encoding is not a `const fn`; a test holds it to
    /// [`FaceLook::new`].
    pub(crate) const UNKNOWN: Self = Self([
        (STORED_NO_TEXTURE >> 8) << LAYER_HIGH_SHIFT,
        0x00FF_00FF | ((STORED_NO_TEXTURE & 0xFF) << LAYER_LOW_SHIFT),
    ]);

    /// The look of the linear RGB `color` with the layer `texture`. A channel
    /// is clamped to `0.0..=1.0`, and NaN is 0. A layer of 4095 or more is
    /// [`NO_TEXTURE`].
    pub fn new(color: [f32; 3], texture: u32) -> Self {
        let [red, green, blue] = color.map(|channel| u32::from(encode(channel)));
        let layer = texture.min(STORED_NO_TEXTURE);
        Self([
            (layer >> 8) << LAYER_HIGH_SHIFT,
            red | (green << 8) | (blue << 16) | ((layer & 0xFF) << LAYER_LOW_SHIFT),
        ])
    }

    /// The two words a record takes this look from: the geometry's bits are 0.
    pub(crate) fn words(self) -> [u32; 2] {
        self.0
    }

    /// The look in the record of these words, without its geometry.
    pub(crate) fn from_words([first, second]: [u32; 2]) -> Self {
        Self([first & (0xF << LAYER_HIGH_SHIFT), second])
    }

    /// The linear RGB color as drawn: the one given to [`FaceLook::new`],
    /// rounded to the nearest sRGB step.
    pub fn color(self) -> [f32; 3] {
        let [red, green, blue, _] = self.0[1].to_le_bytes();
        [red, green, blue].map(decode)
    }

    /// The texture layer, or [`NO_TEXTURE`].
    pub fn texture(self) -> u32 {
        let layer = ((self.0[0] >> LAYER_HIGH_SHIFT) << 8) | (self.0[1] >> LAYER_LOW_SHIFT);
        if layer == STORED_NO_TEXTURE {
            NO_TEXTURE
        } else {
            layer
        }
    }
}

/// A linear channel as the nearest of the 256 sRGB steps (the exact curve of
/// IEC 61966-2-1, not a power of 2.2).
fn encode(linear: f32) -> u8 {
    // `clamp` would keep a NaN.
    let linear = if linear.is_nan() {
        0.0
    } else {
        linear.clamp(0.0, 1.0)
    };
    let srgb = if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    };
    // In 0..=255.5 by the clamp above, and the cast saturates.
    (srgb * 255.0).round() as u8
}

/// The linear value of an sRGB step, the inverse of [`encode`].
fn decode(step: u8) -> f32 {
    let srgb = f32::from(step) / 255.0;
    if srgb <= 0.040_45 {
        srgb / 12.92
    } else {
        ((srgb + 0.055) / 1.055).powf(2.4)
    }
}

#[cfg(test)]
// The floats compared are the same computation run twice, or exact: 0 and 1.
#[allow(clippy::float_cmp)]
mod tests {
    use super::*;

    /// The curve written out again, in `f64`, so that the tests do not check
    /// the code against itself.
    fn linear_of(step: f64) -> f64 {
        let srgb = step / 255.0;
        if srgb <= 0.040_45 {
            srgb / 12.92
        } else {
            ((srgb + 0.055) / 1.055).powf(2.4)
        }
    }

    #[test]
    fn every_step_survives_encoding_and_decoding() {
        for step in 0..=u8::MAX {
            let linear = linear_of(f64::from(step)) as f32;
            let look = FaceLook::new([linear; 3], 0);
            assert_eq!(look.0[1] & 0x00FF_FFFF, u32::from(step) * 0x01_01_01);
            for channel in look.color() {
                assert!((channel - linear).abs() < 1e-6, "step {step}: {channel}");
            }
            // What is drawn encodes to the same look: rounding twice is
            // rounding once.
            assert_eq!(FaceLook::new(look.color(), 0), look, "step {step}");
        }
    }

    #[test]
    fn a_color_comes_back_within_half_a_step() {
        // A little over half a step, for the last bits of the `f32` curve.
        const HALF: f64 = 0.501;
        for i in 0..=10_000_u16 {
            let linear = f32::from(i) / 10_000.0;
            let look = FaceLook::new([linear, 0.0, 1.0], 0);
            let step = f64::from(look.0[1].to_le_bytes()[0]);
            // The curve rises, so "within half a step in sRGB" is "between the
            // linear values half a step to each side".
            let low = linear_of(step - HALF);
            let high = linear_of(step + HALF);
            assert!(
                (low..=high).contains(&f64::from(linear)),
                "{linear} gave step {step}"
            );
            assert_eq!(look.color()[1..], [0.0, 1.0]);
        }
    }

    #[test]
    fn a_color_out_of_range_is_clamped_and_nan_is_black() {
        let look = |color| FaceLook::new(color, 0);
        assert_eq!(look([-1.0, 2.0, f32::NAN]), look([0.0, 1.0, 0.0]));
        assert_eq!(
            look([f32::NEG_INFINITY, f32::INFINITY, -0.0]),
            look([0.0, 1.0, 0.0])
        );
    }

    #[test]
    fn a_layer_survives_and_a_large_one_is_none() {
        let color = [0.5, 0.25, 1.0];
        let plain = FaceLook::new(color, 0).color();
        for layer in [0, 255, 256, 4094, NO_TEXTURE] {
            let look = FaceLook::new(color, layer);
            assert_eq!(look.texture(), layer);
            assert_eq!(look.color(), plain, "layer {layer}");
            // The bits of the geometry stay free.
            assert_eq!(look.0[0] & 0x0FFF_FFFF, 0, "layer {layer}");
        }
        for layer in [4095, 4096, 1 << 20] {
            assert_eq!(FaceLook::new(color, layer).texture(), NO_TEXTURE);
        }
    }

    #[test]
    fn the_bits_are_those_of_the_adr() {
        // Layer 0xABC: 0xA above the geometry, 0xBC above blue.
        let look = FaceLook::new([1.0, 0.0, 1.0], 0xABC);
        assert_eq!(look.0, [0xA000_0000, 0xBCFF_00FF]);
    }

    #[test]
    fn the_unknown_look_is_plain_magenta() {
        assert_eq!(
            FaceLook::UNKNOWN,
            FaceLook::new([1.0, 0.0, 1.0], NO_TEXTURE)
        );
    }
}
