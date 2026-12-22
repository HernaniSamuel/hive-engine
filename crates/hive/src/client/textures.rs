//! The game's texture definitions turned into the array the renderer uploads,
//! and one layer of it replaced from a saved file, for hot reload.

use hive_assets::{TextureArray, TextureError, TextureImage};

use crate::TextureDef;

/// Decodes `defs` into an array whose layer `i` is the picture of `defs[i]`,
/// which is the texture with [`TextureId`](crate::TextureId) `i`.
///
/// # Errors
///
/// The name of the first texture that cannot be used, and why: one that does
/// not decode, else one whose size differs from the first's.
pub(super) fn decode(defs: &[TextureDef]) -> Result<TextureArray, (String, TextureError)> {
    let images = defs
        .iter()
        .map(|def| TextureImage::from_png(&def.png).map_err(|error| (def.name.clone(), error)))
        .collect::<Result<Vec<_>, _>>()?;
    TextureArray::new(&images).map_err(|error| {
        // The array's one other refusal, too many layers, cannot happen:
        // `Setup` declares no more textures than an array holds.
        let layer = match error {
            TextureError::SideMismatch { layer, .. } => layer,
            _ => defs.len().saturating_sub(1),
        };
        let name = defs
            .get(layer)
            .map_or_else(String::new, |def| def.name.clone());
        (name, error)
    })
}

/// Puts the picture of `png`, the content of a PNG file, in `layer` of `array`.
///
/// # Errors
///
/// Why the picture cannot be that layer: it does not decode, or its size is not
/// the array's. The array is then unchanged.
///
/// # Panics
///
/// If `array` has no layer `layer`.
pub(super) fn reload(
    array: &mut TextureArray,
    layer: usize,
    png: &[u8],
) -> Result<(), TextureError> {
    array.replace(layer, &TextureImage::from_png(png)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Image;

    /// A plain opaque picture of `side`, as the PNG a game would declare.
    fn def(name: &str, side: u32) -> TextureDef {
        let image = Image {
            width: side,
            height: side,
            rgba: vec![255; (side * side * 4) as usize],
        };
        TextureDef {
            name: name.to_owned(),
            png: image.to_png().unwrap(),
            path: None,
        }
    }

    #[test]
    fn each_definition_becomes_the_layer_of_its_position() {
        let array = decode(&[def("test:a", 4), def("test:b", 4)]).unwrap();
        assert_eq!((array.side(), array.layers()), (4, 2));
        assert_eq!(decode(&[]).unwrap().layers(), 0);
    }

    #[test]
    fn a_reload_changes_its_layer_and_a_refused_one_changes_nothing() {
        let mut array = decode(&[def("test:a", 4), def("test:b", 4)]).unwrap();
        let before = array.clone();
        let black = Image {
            width: 4,
            height: 4,
            rgba: [0, 0, 0, 255].repeat(16),
        };
        reload(&mut array, 1, &black.to_png().unwrap()).unwrap();
        assert_eq!(array.level(0, 0), before.level(0, 0));
        assert_eq!(array.level(1, 0), black.rgba);

        let changed = array.clone();
        let error = reload(&mut array, 1, b"not a picture").unwrap_err();
        assert!(matches!(error, TextureError::Decode(_)), "{error:?}");
        let error = reload(&mut array, 1, &def("test:b", 8).png).unwrap_err();
        assert!(
            matches!(error, TextureError::SideMismatch { found: 8, .. }),
            "{error:?}"
        );
        assert_eq!(array, changed);
    }

    #[test]
    fn a_picture_of_another_size_is_named() {
        let defs = [def("test:a", 4), def("test:b", 8), def("test:c", 4)];
        let (name, error) = decode(&defs).unwrap_err();
        assert_eq!(name, "test:b");
        assert_eq!(
            error,
            TextureError::SideMismatch {
                layer: 1,
                expected: 4,
                found: 8,
            }
        );
    }
}
