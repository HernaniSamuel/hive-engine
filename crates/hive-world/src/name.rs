//! The one rule for names: blocks, actions and parameters all use it.

/// Whether `name` is `namespace:name`, with both parts non-empty and made of
/// `a-z`, `0-9` and `_`.
///
/// The namespace says who declared the thing (`hive` for the engine, a game's
/// own name for the rest); a single `:` separates the parts.
pub fn is_valid_name(name: &str) -> bool {
    let part_ok = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    };
    // A second `:` ends up in the name part, which `part_ok` rejects.
    name.split_once(':')
        .is_some_and(|(namespace, name)| part_ok(namespace) && part_ok(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn well_formed_names_are_valid() {
        for name in ["game:jump", "g_1:j_2", "hive:air", "a:0", "_:_"] {
            assert!(is_valid_name(name), "{name:?}");
        }
    }

    #[test]
    fn malformed_names_are_invalid() {
        for name in [
            "",
            "jump",
            ":jump",
            "game:",
            ":",
            "Game:jump",
            "game:Jump",
            "game:ju mp",
            "game:jump:high",
            "game-x:jump",
            "gamé:jump",
        ] {
            assert!(!is_valid_name(name), "{name:?}");
        }
    }
}
