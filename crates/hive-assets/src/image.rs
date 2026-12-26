//! One picture: decoding a PNG and checking that it can be a texture.

use std::io::Cursor;

use png::{ColorType, Decoder, Transformations};

use crate::TextureError;

/// The largest side of a texture, in pixels (ADR 0016).
pub const MAX_SIDE: u32 = 256;

/// A picture that can be a texture: square, of a power-of-two side up to
/// [`MAX_SIDE`], opaque, RGBA8 in sRGB, rows top to bottom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextureImage {
    pub(crate) side: u32,
    /// `side * side * 4` bytes.
    pub(crate) rgba: Vec<u8>,
}

impl TextureImage {
    /// Decodes the bytes of a PNG file, of any color type and bit depth, into
    /// RGBA8. The values are taken as sRGB, whatever color profile the file
    /// names. A 16-bit sample keeps its high byte.
    ///
    /// # Errors
    ///
    /// [`TextureError::Size`] from the header alone, before any pixel is
    /// decoded; [`TextureError::Decode`] for a broken or cut-off file;
    /// [`TextureError::Transparent`] when a pixel's alpha, as RGBA8, is below
    /// 255.
    pub fn from_png(bytes: &[u8]) -> Result<Self, TextureError> {
        let mut decoder = Decoder::new(Cursor::new(bytes));
        // Neither changes a pixel, and both make the decoder allocate.
        decoder.set_ignore_text_chunk(true);
        decoder.set_ignore_iccp_chunk(true);
        // `ALPHA` expands palettes, low bit depths and `tRNS` and adds the
        // alpha channel where there is none, so only two layouts come out.
        decoder.set_transformations(Transformations::ALPHA | Transformations::STRIP_16);
        let header = decoder.read_header_info().map_err(decode_error)?;
        let side = check_size(header.width, header.height)?;
        let mut reader = decoder.read_info().map_err(decode_error)?;
        let length = reader
            .output_buffer_size()
            .ok_or_else(|| TextureError::Decode("the picture does not fit in memory".into()))?;
        let mut pixels = vec![0; length];
        let frame = reader.next_frame(&mut pixels).map_err(decode_error)?;
        // Reads to the end, so that a file cut off after its pixels, such as
        // one still being saved, is refused too.
        reader.finish().map_err(decode_error)?;
        pixels.truncate(frame.buffer_size());
        let rgba = match frame.color_type {
            ColorType::Rgba => pixels,
            ColorType::GrayscaleAlpha => pixels
                .chunks_exact(2)
                .flat_map(|p| [p[0], p[0], p[0], p[1]])
                .collect(),
            other => {
                return Err(TextureError::Decode(format!(
                    "the decoder gave {other:?} pixels"
                )));
            }
        };
        Self::from_rgba8(side, rgba)
    }

    /// The side of the picture, in pixels.
    pub fn side(&self) -> u32 {
        self.side
    }

    /// Takes `side * side` RGBA8 pixels in sRGB, rows top to bottom.
    ///
    /// # Errors
    ///
    /// In this order: [`TextureError::Size`] for a side that is not a power of
    /// two up to [`MAX_SIDE`], [`TextureError::Length`] when `rgba` is not
    /// `side * side * 4` bytes, and [`TextureError::Transparent`] when an
    /// alpha is below 255.
    pub fn from_rgba8(side: u32, rgba: Vec<u8>) -> Result<Self, TextureError> {
        let side = check_size(side, side)?;
        if rgba.len() != side as usize * side as usize * 4 {
            return Err(TextureError::Length);
        }
        if rgba.chunks_exact(4).any(|p| p[3] != u8::MAX) {
            return Err(TextureError::Transparent);
        }
        Ok(Self { side, rgba })
    }
}

/// The side of a `width` x `height` texture, if there is one.
fn check_size(width: u32, height: u32) -> Result<u32, TextureError> {
    if width == height && width.is_power_of_two() && width <= MAX_SIDE {
        Ok(width)
    } else {
        Err(TextureError::Size { width, height })
    }
}

#[allow(clippy::needless_pass_by_value)] // the shape `map_err` wants
fn decode_error(error: png::DecodingError) -> TextureError {
    TextureError::Decode(error.to_string())
}

#[cfg(test)]
mod tests {
    use png::{BitDepth, Encoder};

    use super::*;

    /// A PNG of `data`, which is laid out as `color` and `depth` say.
    fn png_of(
        (width, height): (u32, u32),
        color: ColorType,
        depth: BitDepth,
        data: &[u8],
        palette: Option<&[u8]>,
        trns: Option<&[u8]>,
    ) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = Encoder::new(&mut bytes, width, height);
        encoder.set_color(color);
        encoder.set_depth(depth);
        if let Some(palette) = palette {
            encoder.set_palette(palette.to_vec());
        }
        if let Some(trns) = trns {
            encoder.set_trns(trns.to_vec());
        }
        let mut writer = encoder.write_header().expect("write the header");
        writer.write_image_data(data).expect("write the pixels");
        writer.finish().expect("finish the file");
        bytes
    }

    fn rgba_png(width: u32, height: u32, alpha: u8) -> Vec<u8> {
        let data = [10, 20, 30, alpha].repeat((width * height) as usize);
        png_of(
            (width, height),
            ColorType::Rgba,
            BitDepth::Eight,
            &data,
            None,
            None,
        )
    }

    /// The image of the RGBA8 pixels of `side` x `side` colors.
    fn expected(side: u32, colors: &[[u8; 3]]) -> TextureImage {
        let rgba = colors
            .iter()
            .flat_map(|&[r, g, b]| [r, g, b, 255])
            .collect();
        TextureImage::from_rgba8(side, rgba).expect("a valid image")
    }

    #[test]
    fn every_color_type_and_depth_of_a_grey_picture_decodes_to_the_same_pixels() {
        // Four greys that 2 bits hold exactly: 0, 1, 2 and 3 times 85.
        let grey: [u8; 4] = [0, 85, 170, 255];
        let want = expected(2, &grey.map(|v| [v, v, v]));
        let wide = |v: &u8| [*v, *v]; // v * 257, big endian
        let palette: Vec<u8> = grey.iter().flat_map(|&v| [v, v, v]).collect();
        let cases: [(&str, ColorType, BitDepth, Vec<u8>); 10] = [
            (
                "grey 8",
                ColorType::Grayscale,
                BitDepth::Eight,
                grey.to_vec(),
            ),
            // Two pixels a byte per row, from the high bits: (0, 1), (2, 3).
            (
                "grey 2",
                ColorType::Grayscale,
                BitDepth::Two,
                vec![0b0001_0000, 0b1011_0000],
            ),
            (
                "grey 16",
                ColorType::Grayscale,
                BitDepth::Sixteen,
                grey.iter().flat_map(wide).collect(),
            ),
            (
                "grey alpha",
                ColorType::GrayscaleAlpha,
                BitDepth::Eight,
                grey.iter().flat_map(|&v| [v, 255]).collect(),
            ),
            (
                "palette 8",
                ColorType::Indexed,
                BitDepth::Eight,
                vec![0, 1, 2, 3],
            ),
            (
                "palette 2",
                ColorType::Indexed,
                BitDepth::Two,
                vec![0b0001_0000, 0b1011_0000],
            ),
            (
                "rgb",
                ColorType::Rgb,
                BitDepth::Eight,
                grey.iter().flat_map(|&v| [v, v, v]).collect(),
            ),
            (
                "rgba",
                ColorType::Rgba,
                BitDepth::Eight,
                grey.iter().flat_map(|&v| [v, v, v, 255]).collect(),
            ),
            (
                "rgb 16",
                ColorType::Rgb,
                BitDepth::Sixteen,
                grey.iter().flat_map(|&v| [v; 6]).collect(),
            ),
            (
                "rgba 16",
                ColorType::Rgba,
                BitDepth::Sixteen,
                grey.iter()
                    .flat_map(|&v| [v, v, v, v, v, v, 255, 255])
                    .collect(),
            ),
        ];
        for (name, color, depth, data) in cases {
            let indexed = (color == ColorType::Indexed).then_some(palette.as_slice());
            let bytes = png_of((2, 2), color, depth, &data, indexed, None);
            assert_eq!(TextureImage::from_png(&bytes), Ok(want.clone()), "{name}");
        }
    }

    #[test]
    fn channels_and_rows_keep_their_order() {
        let colors = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [9, 8, 7]];
        let data: Vec<u8> = colors.concat();
        let rgb = png_of((2, 2), ColorType::Rgb, BitDepth::Eight, &data, None, None);
        let indexed = png_of(
            (2, 2),
            ColorType::Indexed,
            BitDepth::Eight,
            &[0, 1, 2, 3],
            Some(&data),
            None,
        );
        assert_eq!(TextureImage::from_png(&rgb), Ok(expected(2, &colors)));
        assert_eq!(TextureImage::from_png(&indexed), Ok(expected(2, &colors)));
    }

    #[test]
    fn the_smallest_and_the_largest_side_are_accepted() {
        for side in [1, MAX_SIDE] {
            let image = TextureImage::from_png(&rgba_png(side, side, 255)).expect("a texture");
            assert_eq!(image.side, side);
            assert_eq!(image.rgba.len(), (side * side * 4) as usize);
        }
    }

    #[test]
    fn a_size_that_is_no_texture_is_refused() {
        for (width, height) in [(4, 2), (2, 4), (3, 3), (MAX_SIDE * 2, MAX_SIDE * 2)] {
            assert_eq!(
                TextureImage::from_png(&rgba_png(width, height, 255)),
                Err(TextureError::Size { width, height })
            );
        }
        for side in [0, 3, MAX_SIDE * 2] {
            assert_eq!(
                TextureImage::from_rgba8(side, Vec::new()),
                Err(TextureError::Size {
                    width: side,
                    height: side
                })
            );
        }
    }

    #[test]
    fn a_huge_size_is_refused_from_the_header() {
        // A header and no pixels: square and a power of two, so only the limit
        // refuses it, and anything that went on to the pixels (4 EiB of them)
        // would fail otherwise than with `Size`.
        let side = 1 << 30;
        let mut bytes = Vec::new();
        let mut encoder = Encoder::new(&mut bytes, side, side);
        encoder.set_color(ColorType::Rgba);
        encoder.set_depth(BitDepth::Eight);
        drop(encoder.write_header().expect("write the header"));
        assert_eq!(
            TextureImage::from_png(&bytes),
            Err(TextureError::Size {
                width: side,
                height: side
            })
        );
    }

    #[test]
    fn a_file_cut_off_anywhere_is_refused() {
        let bytes = rgba_png(4, 4, 255);
        for length in 0..bytes.len() {
            assert!(
                matches!(
                    TextureImage::from_png(&bytes[..length]),
                    Err(TextureError::Decode(_))
                ),
                "cut to {length} of {} bytes",
                bytes.len()
            );
        }
    }

    #[test]
    fn bytes_that_are_no_png_are_refused() {
        assert!(matches!(
            TextureImage::from_png(b"not a picture at all"),
            Err(TextureError::Decode(_))
        ));
    }

    #[test]
    fn any_alpha_below_255_is_refused() {
        assert_eq!(
            TextureImage::from_png(&rgba_png(2, 2, 254)),
            Err(TextureError::Transparent)
        );
        // One pixel of the four, made transparent by a palette's `tRNS`.
        let palette = [0, 0, 0, 255, 255, 255];
        let indexed = png_of(
            (2, 2),
            ColorType::Indexed,
            BitDepth::Eight,
            &[0, 0, 0, 1],
            Some(&palette),
            Some(&[255, 0]),
        );
        assert_eq!(
            TextureImage::from_png(&indexed),
            Err(TextureError::Transparent)
        );
        // The same by the color key of an RGB picture (16 bits a channel).
        let keyed = png_of(
            (1, 1),
            ColorType::Rgb,
            BitDepth::Eight,
            &[1, 2, 3],
            None,
            Some(&[0, 1, 0, 2, 0, 3]),
        );
        assert_eq!(
            TextureImage::from_png(&keyed),
            Err(TextureError::Transparent)
        );
        let mut rgba = vec![255; 16];
        rgba[15] = 0;
        assert_eq!(
            TextureImage::from_rgba8(2, rgba),
            Err(TextureError::Transparent)
        );
    }

    #[test]
    fn rgba8_of_the_wrong_length_is_refused() {
        for length in [15, 17] {
            assert_eq!(
                TextureImage::from_rgba8(2, vec![255; length]),
                Err(TextureError::Length)
            );
        }
    }
}
