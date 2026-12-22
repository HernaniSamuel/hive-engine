//! Why a picture or a texture array is refused.

use std::fmt;

use crate::{MAX_LAYERS, MAX_SIDE};

/// Why [`TextureImage`](crate::TextureImage) or
/// [`TextureArray`](crate::TextureArray) refused what it was given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextureError {
    /// The bytes are not a whole, readable PNG: the decoder's message.
    Decode(String),
    /// The picture is not square, its side is not a power of two, or it is
    /// over [`MAX_SIDE`].
    Size {
        /// The width of the refused picture.
        width: u32,
        /// The height of the refused picture.
        height: u32,
    },
    /// The RGBA8 bytes do not number `side * side * 4`.
    Length,
    /// A pixel has an alpha below 255: textures are opaque.
    Transparent,
    /// A picture's side differs from that of the array.
    SideMismatch {
        /// The layer the picture was meant for.
        layer: usize,
        /// The side of the array.
        expected: u32,
        /// The side of the picture.
        found: u32,
    },
    /// More than [`MAX_LAYERS`] pictures for one array.
    TooManyLayers,
}

impl fmt::Display for TextureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Decode(message) => write!(f, "not a readable PNG: {message}"),
            Self::Size { width, height } => write!(
                f,
                "the picture is {width}x{height}: a texture is square, its side \
                 a power of two up to {MAX_SIDE}"
            ),
            Self::Length => write!(f, "the pixels do not match the side of the picture"),
            Self::Transparent => write!(
                f,
                "the picture has transparent pixels: every alpha must be 255"
            ),
            Self::SideMismatch {
                layer,
                expected,
                found,
            } => write!(
                f,
                "the texture of layer {layer} has side {found}, the others {expected}: \
                 all textures have one size"
            ),
            Self::TooManyLayers => write!(f, "more than {MAX_LAYERS} textures"),
        }
    }
}

impl std::error::Error for TextureError {}
