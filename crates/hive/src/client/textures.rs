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
    let images = defs.iter().map(image).collect::<Result<Vec<_>, _>>()?;
    array_of(defs, &images)
}

/// The array of a reload (ADR 0036): [`decode`], except that the textures at
/// the ids in `dropped`, which the new module no longer declares, keep their
/// layer whatever their picture: solid magenta if it is not of the new size.
/// The new size is that of the first texture still declared, or `side_before`,
/// the running array's, if none is.
///
/// # Errors
///
/// As [`decode`], for the declared textures alone.
pub(super) fn decode_reload(
    defs: &[TextureDef],
    dropped: &[usize],
    side_before: u32,
) -> Result<TextureArray, (String, TextureError)> {
    let declared = defs
        .iter()
        .enumerate()
        .map(|(id, def)| (!dropped.contains(&id)).then(|| image(def)).transpose())
        .collect::<Result<Vec<_>, _>>()?;
    let side = declared
        .iter()
        .flatten()
        .next()
        .map_or(side_before, TextureImage::side);
    let images = defs
        .iter()
        .zip(declared)
        .map(|(def, declared)| match declared {
            Some(picture) => Ok(picture),
            None => match image(def) {
                Ok(old) if old.side() == side => Ok(old),
                _ => magenta(side).map_err(|error| (def.name.clone(), error)),
            },
        })
        .collect::<Result<Vec<_>, _>>()?;
    array_of(defs, &images)
}

/// The picture of `def`.
fn image(def: &TextureDef) -> Result<TextureImage, (String, TextureError)> {
    TextureImage::from_png(&def.png).map_err(|error| (def.name.clone(), error))
}

/// A picture of `side` in solid magenta, the color of what a game no longer
/// declares (ADR 0030, 0036).
fn magenta(side: u32) -> Result<TextureImage, TextureError> {
    let pixels = (side as usize).saturating_mul(side as usize);
    TextureImage::from_rgba8(side, [255, 0, 255, 255].repeat(pixels))
}

/// `images`, those of `defs`, as an array.
fn array_of(
    defs: &[TextureDef],
    images: &[TextureImage],
) -> Result<TextureArray, (String, TextureError)> {
    TextureArray::new(images).map_err(|error| {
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
    fn a_dropped_texture_of_another_size_turns_magenta() {
        let magenta = [255, 0, 255, 255];
        // Redrawn at 8, with `b` no longer declared and still 4.
        let defs = [def("test:a", 8), def("test:b", 4), def("test:c", 8)];
        let array = decode_reload(&defs, &[1], 4).unwrap();
        assert_eq!((array.side(), array.layers()), (8, 3));
        assert_eq!(array.level(1, 0), magenta.repeat(64));
        assert_eq!(array.level(0, 0), [255; 8 * 8 * 4]);
        // At the same size it keeps its picture.
        let array = decode_reload(&defs[..2], &[0], 4);
        assert_eq!(array.unwrap().level(0, 0), magenta.repeat(16));
        // With none declared, the running array's size is kept.
        let array = decode_reload(&defs[..2], &[0, 1], 4).unwrap();
        assert_eq!((array.side(), array.layers()), (4, 2));
        assert_eq!(array.level(0, 0), magenta.repeat(16));
        assert_eq!(array.level(1, 0), [255; 4 * 4 * 4]);
    }

    #[test]
    fn a_declared_picture_that_cannot_be_used_refuses_the_reload() {
        let defs = [def("test:a", 4), def("test:b", 8), def("test:c", 16)];
        let (name, _) = decode_reload(&defs, &[0], 4).unwrap_err();
        assert_eq!(name, "test:c");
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
