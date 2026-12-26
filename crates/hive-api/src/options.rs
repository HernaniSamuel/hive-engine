//! What a launcher tells the game it starts: named texts (ADR 0035), since a
//! module has no command line.

/// The options a game is made from: (name, text) pairs from its launcher. What
/// the names mean is the game's, which takes its own default for a name it was
/// not given.
///
/// # Examples
///
/// ```
/// let options = hive_api::Options::new().with("world", "shapes");
/// assert_eq!(options.get("world"), Some("shapes"));
/// assert_eq!(options.get("seed"), None);
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Options(Vec<(String, String)>);

impl Options {
    /// No options.
    pub fn new() -> Self {
        Self::default()
    }

    /// These options with `name` given `text`, in place of what it had.
    #[must_use]
    pub fn with(mut self, name: &str, text: &str) -> Self {
        match self.0.iter_mut().find(|(known, _)| known == name) {
            Some((_, old)) => text.clone_into(old),
            None => self.0.push((name.to_owned(), text.to_owned())),
        }
        self
    }

    /// The (name, text) pairs, in the order the names were first given, for
    /// the encoding.
    pub(crate) fn pairs(&self) -> &[(String, String)] {
        &self.0
    }

    /// The text of `name`, if it was given one.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(known, _)| known == name)
            .map(|(_, text)| text.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_has_the_last_text_given_to_it() {
        let options = Options::new()
            .with("world", "terrain")
            .with("opening", "")
            .with("world", "shapes");
        assert_eq!(options.get("world"), Some("shapes"));
        assert_eq!(options.get("opening"), Some(""));
        assert_eq!(options.get("World"), None);
        assert_eq!(Options::new().get("world"), None);
        assert_eq!(
            options,
            Options::new().with("world", "shapes").with("opening", "")
        );
    }
}
