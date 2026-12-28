//! The `jobs` settings group of the debug panel: whether the web's workers take
//! jobs (ADR 0043).
//!
//! Only a page shows it, since only there do workers exist. It is no
//! [`Setting`](crate::Setting) of the Game API: it changes how fast a chunk
//! comes, never what is in it, and belongs to whoever measures.

use hive_diagnostics::{Settings, SettingsVisitor};

/// The settings of the group `jobs`, held by the app loop.
///
/// Not part of `hive-jobs`, so that the pool does not depend on the panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct JobSettings {
    /// Whether the workers take jobs, what `Jobs::set_workers` is told.
    pub(super) web_workers: bool,
}

impl Default for JobSettings {
    fn default() -> Self {
        Self { web_workers: true }
    }
}

impl JobSettings {
    /// The group as the panel is given it: only on the `web`, as a desktop's
    /// threads cannot be switched off.
    pub(super) fn group(&mut self, web: bool) -> Option<&mut dyn Settings> {
        web.then_some(self as &mut dyn Settings)
    }

    /// Tells the pool, through `set_workers`, what the settings say.
    pub(super) fn apply(self, set_workers: impl FnOnce(bool)) {
        set_workers(self.web_workers);
    }
}

impl Settings for JobSettings {
    fn name(&self) -> &'static str {
        "jobs"
    }

    fn visit(&mut self, visitor: &mut dyn SettingsVisitor) {
        visitor.toggle("web workers", &mut self.web_workers);
    }
}

#[cfg(test)]
mod tests {
    use hive_diagnostics::{Metric, Quality, Slider};

    use super::*;

    /// Turns every toggle over, as a click on each does, and keeps the labels.
    #[derive(Default)]
    struct Click(Vec<&'static str>);

    impl SettingsVisitor for Click {
        fn toggle(&mut self, label: &'static str, value: &mut bool) {
            self.0.push(label);
            *value = !*value;
        }

        fn quality(&mut self, _: &'static str, _: &mut Quality) {}

        fn budget(&mut self, _: Metric, _: &mut std::time::Duration) {}

        fn choice(&mut self, _: &'static str, _: &'static [&'static str], _: &mut usize) {}

        fn slider(&mut self, _: &Slider, _: &mut f32) {}
    }

    #[test]
    fn the_group_is_there_on_the_web_only() {
        let mut settings = JobSettings::default();
        assert_eq!(settings.group(true).map(|group| group.name()), Some("jobs"));
        assert!(settings.group(false).is_none());
    }

    #[test]
    fn the_toggle_reaches_the_pool() {
        let mut settings = JobSettings::default();
        let told = |settings: JobSettings| {
            let mut on = None;
            settings.apply(|value| on = Some(value));
            on
        };
        assert_eq!(told(settings), Some(true), "workers take jobs at first");

        let mut click = Click::default();
        settings.group(true).unwrap().visit(&mut click);
        assert_eq!(click.0, ["web workers"]);
        assert_eq!(told(settings), Some(false));

        settings.group(true).unwrap().visit(&mut click);
        assert_eq!(told(settings), Some(true));
    }
}
