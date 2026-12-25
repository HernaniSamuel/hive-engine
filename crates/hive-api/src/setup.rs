//! What a game declares of its actions and textures.

use crate::Button;

/// An action as declared: its name and the button it is bound to by default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionDef {
    /// The name, `namespace:name`.
    pub name: String,
    /// The button bound to the action until a player rebinds it.
    pub default: Button,
}

/// A texture as declared: its name and the bytes of its picture (ADR 0016).
///
/// [`texture!`](crate::texture!) builds one from a file of the game's crate.
///
/// `Setup::texture` checks the name and the number of textures, not the
/// picture: the client decodes it when it starts, and a headless build never
/// looks at it. A texture that can be drawn is a PNG that is square, opaque,
/// of a power-of-two side up to 256, the same side for all of a game's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextureDef {
    /// The name, `namespace:name`; the `hive` namespace is the engine's.
    pub name: String,
    /// The bytes of a PNG file.
    pub png: Vec<u8>,
    /// The file the bytes came from, if the game wants it known: what hot
    /// reload watches on desktop (`Config::hot_reload`). A file that does not
    /// exist is not an error: it is logged and not watched.
    pub path: Option<String>,
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_texture_macro_embeds_the_file_and_names_its_path() {
        // Any file of this crate will do: the macro does not read it as a PNG.
        let def = crate::texture!("game:manifest", "Cargo.toml");
        assert_eq!(def.name, "game:manifest");
        assert_eq!(def.png, include_bytes!("../Cargo.toml"));
        // Only a debug build names it.
        assert_eq!(def.path.is_some(), cfg!(debug_assertions));
        if let Some(path) = def.path {
            assert_eq!(std::fs::read(path).unwrap(), def.png);
        }
    }
}
