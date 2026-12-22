//! The layers of a texture array and their mip levels.

use crate::{TextureError, TextureImage};

/// The most layers of a [`TextureArray`]: WebGPU guarantees no more
/// (`maxTextureArrayLayers`, ADR 0016).
pub const MAX_LAYERS: usize = 256;

/// Pictures of one size as the layers of a texture array, in RGBA8 sRGB, each
/// with every mip level down to 1x1. May be empty (a game with no textures),
/// and then its side and number of levels are 0.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextureArray {
    side: u32,
    /// `layers[layer][mip]`, each `(side >> mip)^2 * 4` bytes.
    layers: Vec<Vec<Vec<u8>>>,
}

impl TextureArray {
    /// An array whose layer `n` is `images[n]`, with its mip levels made.
    ///
    /// # Errors
    ///
    /// [`TextureError::TooManyLayers`] past [`MAX_LAYERS`] images, and
    /// [`TextureError::SideMismatch`] for the first image whose side is not
    /// that of the first one.
    pub fn new(images: &[TextureImage]) -> Result<Self, TextureError> {
        if images.len() > MAX_LAYERS {
            return Err(TextureError::TooManyLayers);
        }
        let side = images.first().map_or(0, |image| image.side);
        for (layer, image) in images.iter().enumerate() {
            check_side(layer, side, image)?;
        }
        let layers = images.iter().map(mip_chain).collect();
        Ok(Self { side, layers })
    }

    /// Puts `image` in place of `layer`, all its mip levels included. On an
    /// error the array is unchanged.
    ///
    /// # Errors
    ///
    /// [`TextureError::SideMismatch`] when `image` has another side.
    ///
    /// # Panics
    ///
    /// When `layer` is not below [`layers`](Self::layers).
    pub fn replace(&mut self, layer: usize, image: &TextureImage) -> Result<(), TextureError> {
        let slot = &mut self.layers[layer];
        check_side(layer, self.side, image)?;
        *slot = mip_chain(image);
        Ok(())
    }

    /// The side of level 0, in pixels; 0 for an empty array.
    pub fn side(&self) -> u32 {
        self.side
    }

    /// The number of layers.
    pub fn layers(&self) -> usize {
        self.layers.len()
    }

    /// The number of mip levels of each layer, level 0 included; 0 for an
    /// empty array.
    pub fn mip_levels(&self) -> u32 {
        // A side is a power of two: 16 halves to 8, 4, 2 and 1.
        u32::BITS - self.side.leading_zeros()
    }

    /// The pixels of one mip level of one layer: RGBA8 sRGB, rows top to
    /// bottom, `side >> mip` pixels a side.
    ///
    /// # Panics
    ///
    /// When `layer` is not below [`layers`](Self::layers) or `mip` is not
    /// below [`mip_levels`](Self::mip_levels).
    pub fn level(&self, layer: usize, mip: u32) -> &[u8] {
        &self.layers[layer][mip as usize]
    }
}

fn check_side(layer: usize, expected: u32, image: &TextureImage) -> Result<(), TextureError> {
    if image.side == expected {
        Ok(())
    } else {
        Err(TextureError::SideMismatch {
            layer,
            expected,
            found: image.side,
        })
    }
}

/// The image and its mip levels down to 1x1. Each texel is the mean of 2x2 of
/// the level before, in linear light: averaging sRGB values would darken the
/// picture with distance. The means are carried in `f32` from level to level,
/// so that rounding to 8 bits does not add up.
fn mip_chain(image: &TextureImage) -> Vec<Vec<u8>> {
    let mut levels = vec![image.rgba.clone()];
    let mut linear: Vec<[f32; 3]> = image
        .rgba
        .chunks_exact(4)
        .map(|p| [p[0], p[1], p[2]].map(to_linear))
        .collect();
    let mut side = image.side as usize;
    while side > 1 {
        let half = side / 2;
        linear = (0..half * half)
            .map(|i| {
                let at = (i / half) * 2 * side + (i % half) * 2;
                let four = [at, at + 1, at + side, at + side + 1].map(|j| linear[j]);
                std::array::from_fn(|c| four.iter().map(|texel| texel[c]).sum::<f32>() / 4.0)
            })
            .collect();
        side = half;
        levels.push(
            linear
                .iter()
                // Every alpha of a `TextureImage` is 255, and so is its mean.
                .flat_map(|&[r, g, b]| [to_srgb(r), to_srgb(g), to_srgb(b), u8::MAX])
                .collect(),
        );
    }
    levels
}

/// The linear light of an sRGB byte, in `0.0..=1.0` (IEC 61966-2-1).
fn to_linear(value: u8) -> f32 {
    let value = f32::from(value) / 255.0;
    if value <= 0.040_45 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

/// The nearest sRGB byte of a linear light in `0.0..=1.0`.
fn to_srgb(linear: f32) -> u8 {
    let value = if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    };
    (value * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An image whose pixel `(x, y)` is `color(x, y)`.
    fn image(side: u32, color: impl Fn(u32, u32) -> [u8; 3]) -> TextureImage {
        let rgba = (0..side * side)
            .flat_map(|i| {
                let [r, g, b] = color(i % side, i / side);
                [r, g, b, 255]
            })
            .collect();
        TextureImage::from_rgba8(side, rgba).expect("a valid image")
    }

    fn plain(side: u32, value: u8) -> TextureImage {
        image(side, |_, _| [value; 3])
    }

    #[test]
    fn a_checkerboard_averages_in_linear_light() {
        let board = image(4, |x, y| [if (x + y) % 2 == 0 { 0 } else { 255 }; 3]);
        let array = TextureArray::new(&[board]).expect("one layer");
        // Half the light is sRGB 188; the mean of the bytes would be 128.
        assert_eq!(array.level(0, 1), [188, 188, 188, 255].repeat(4));
        assert_eq!(array.level(0, 2), [188, 188, 188, 255]);
    }

    #[test]
    fn each_channel_and_each_quadrant_is_averaged_on_its_own() {
        let quadrants = [[200, 0, 0], [0, 150, 0], [0, 0, 100], [30, 60, 90]];
        let picture = image(4, |x, y| quadrants[(y / 2 * 2 + x / 2) as usize]);
        let array = TextureArray::new(&[picture]).expect("one layer");
        let want: Vec<u8> = quadrants
            .iter()
            .flat_map(|&[r, g, b]| [r, g, b, 255])
            .collect();
        assert_eq!(array.level(0, 1), want);
    }

    #[test]
    fn a_plain_color_is_the_same_at_every_level() {
        for value in 0..=u8::MAX {
            let array = TextureArray::new(&[plain(2, value)]).expect("one layer");
            assert_eq!(array.level(0, 1), [value, value, value, 255]);
        }
    }

    #[test]
    fn levels_go_down_to_one_pixel() {
        for (side, levels) in [(1, 1), (2, 2), (16, 5), (256, 9)] {
            let array = TextureArray::new(&[plain(side, 7)]).expect("one layer");
            assert_eq!(array.side(), side);
            assert_eq!(array.mip_levels(), levels, "side {side}");
            for mip in 0..levels {
                let across = (side >> mip) as usize;
                assert_eq!(array.level(0, mip).len(), across * across * 4);
            }
        }
    }

    #[test]
    fn an_empty_array_is_valid() {
        let array = TextureArray::new(&[]).expect("no textures");
        assert_eq!(
            (array.side(), array.layers(), array.mip_levels()),
            (0, 0, 0)
        );
    }

    #[test]
    fn layers_keep_the_order_of_the_images() {
        let array = TextureArray::new(&[plain(2, 10), plain(2, 20)]).expect("two layers");
        assert_eq!(array.layers(), 2);
        assert_eq!(array.level(0, 0), plain(2, 10).rgba);
        assert_eq!(array.level(1, 0), plain(2, 20).rgba);
    }

    #[test]
    fn images_of_two_sizes_are_refused() {
        assert_eq!(
            TextureArray::new(&[plain(4, 0), plain(4, 0), plain(2, 0)]),
            Err(TextureError::SideMismatch {
                layer: 2,
                expected: 4,
                found: 2
            })
        );
    }

    #[test]
    fn layers_past_the_limit_are_refused() {
        let mut images = vec![plain(1, 0); MAX_LAYERS];
        assert!(TextureArray::new(&images).is_ok());
        images.push(plain(1, 0));
        assert_eq!(TextureArray::new(&images), Err(TextureError::TooManyLayers));
    }

    #[test]
    fn replace_changes_one_layer_at_every_level() {
        let images = [plain(4, 10), plain(4, 20), plain(4, 30)];
        let mut array = TextureArray::new(&images).expect("three layers");
        array.replace(1, &plain(4, 99)).expect("the same side");
        let want = TextureArray::new(&[plain(4, 10), plain(4, 99), plain(4, 30)]);
        assert_eq!(Ok(array), want);
    }

    #[test]
    fn replace_refuses_another_side_and_changes_nothing() {
        let mut array = TextureArray::new(&[plain(4, 10), plain(4, 20)]).expect("two layers");
        let before = array.clone();
        assert_eq!(
            array.replace(1, &plain(8, 99)),
            Err(TextureError::SideMismatch {
                layer: 1,
                expected: 4,
                found: 8
            })
        );
        assert_eq!(array, before);
    }
}
