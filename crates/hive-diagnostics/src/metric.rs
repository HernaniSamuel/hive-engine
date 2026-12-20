//! The name of a metric, checked when it is declared.

/// The stable name of one metric: `frame`, `render.ui`, `mesh`.
///
/// A name is one or more segments joined by single dots; a segment is made of
/// lowercase ASCII letters, digits and underscores (`a_1.b2` is valid, `Frame`,
/// `.a`, `a.`, `a..b` and `a-b` are not). The dots group a system's parts under
/// its name (`render.acquire` belongs to `render`); nothing else reads them.
///
/// [`Metric::new`] is a `const fn`, so a name declared as a constant is
/// checked by the compiler:
///
/// ```
/// use hive_diagnostics::Metric;
///
/// const RENDER_UI: Metric = Metric::new("render.ui");
/// assert_eq!(RENDER_UI.name(), "render.ui");
/// ```
///
/// ```compile_fail
/// use hive_diagnostics::Metric;
///
/// const BAD: Metric = Metric::new("Render.UI");
/// ```
///
/// Metrics are ordered, and compared, by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Metric(&'static str);

impl Metric {
    /// Names a metric.
    ///
    /// # Panics
    ///
    /// Panics if the name is empty, has an empty segment (a leading or
    /// trailing dot, or two dots in a row), or has a character other than
    /// `a-z`, `0-9`, `_` and `.`. In a `const` the panic is a compile error.
    pub const fn new(name: &'static str) -> Self {
        let bytes = name.as_bytes();
        assert!(!bytes.is_empty(), "a metric name is empty");
        // True at the start of a segment, where a dot would leave it empty.
        let mut segment_empty = true;
        let mut i = 0;
        while i < bytes.len() {
            let byte = bytes[i];
            if byte == b'.' {
                assert!(
                    !segment_empty,
                    "a metric name has an empty segment (a leading dot or two dots in a row)"
                );
                segment_empty = true;
            } else {
                assert!(
                    matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'_'),
                    "a metric name has a character other than a-z, 0-9, `_` and `.`"
                );
                segment_empty = false;
            }
            i += 1;
        }
        assert!(!segment_empty, "a metric name ends with a dot");
        Self(name)
    }

    /// The name, as given to [`Metric::new`].
    pub const fn name(self) -> &'static str {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::catch_unwind;

    #[test]
    fn accepts_well_formed_names() {
        for name in ["frame", "render.ui", "a_1.b2", "a.b.c", "_", "0"] {
            assert_eq!(Metric::new(name).name(), name);
        }
    }

    #[test]
    fn a_const_name_is_checked_at_compile_time() {
        const FRAME: Metric = Metric::new("frame");
        assert_eq!(FRAME.name(), "frame");
    }

    #[test]
    fn rejects_malformed_names() {
        for name in ["", "Frame", ".a", "a.", "a..b", "a-b", ".", "a b", "é"] {
            assert!(
                catch_unwind(|| Metric::new(name)).is_err(),
                "{name:?} was accepted"
            );
        }
    }

    #[test]
    fn metrics_order_and_compare_by_name() {
        let frame = Metric::new("frame");
        let work = Metric::new("frame.work");
        assert!(frame < work);
        assert_eq!(frame, Metric::new("frame"));
        assert!(Metric::new("render") < Metric::new("sim"));
    }
}
