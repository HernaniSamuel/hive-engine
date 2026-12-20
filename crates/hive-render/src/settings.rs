//! The renderer's settings (contract 4): what the debug panel can change.

use hive_diagnostics::{Settings, SettingsVisitor};

/// The settings of [`Renderer`](crate::Renderer), applied with
/// [`Renderer::apply_settings`](crate::Renderer::apply_settings).
///
/// It implements [`Settings`] under the name `render`, so the debug panel
/// lists its fields without this crate knowing the panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderSettings {
    /// Wait for the display's refresh before showing a frame (`Fifo`), so the
    /// frame rate follows the display. Off asks for the lowest-latency mode
    /// the platform offers instead (wgpu's `AutoNoVsync`: `FifoRelaxed`,
    /// `Immediate` or `Mailbox`, else `Fifo` where there is none, as on the
    /// web), which may tear.
    pub vsync: bool,
}

impl Default for RenderSettings {
    /// Vsync on: the one mode every platform has, and no tearing.
    fn default() -> Self {
        Self { vsync: true }
    }
}

impl Settings for RenderSettings {
    fn name(&self) -> &'static str {
        "render"
    }

    fn visit(&mut self, visitor: &mut dyn SettingsVisitor) {
        visitor.toggle("vsync", &mut self.vsync);
    }
}

/// The present mode for a `vsync` setting.
///
/// On: `Fifo`, the only mode every platform has. Off: `AutoNoVsync`, wgpu's
/// own choice of the best mode that does not wait for the display
/// (`FifoRelaxed`, `Immediate`, `Mailbox`, in that order of preference),
/// falling back to `Fifo` where the platform has none, such as the web.
pub(crate) fn present_mode(vsync: bool) -> wgpu::PresentMode {
    if vsync {
        wgpu::PresentMode::Fifo
    } else {
        wgpu::PresentMode::AutoNoVsync
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Records the fields it is shown.
    #[derive(Default)]
    struct Fields {
        toggles: Vec<(&'static str, bool)>,
        others: usize,
    }

    impl SettingsVisitor for Fields {
        fn toggle(&mut self, label: &'static str, value: &mut bool) {
            self.toggles.push((label, *value));
        }

        fn quality(&mut self, _: &'static str, _: &mut hive_diagnostics::Quality) {
            self.others += 1;
        }

        fn budget(&mut self, _: hive_diagnostics::Metric, _: &mut std::time::Duration) {
            self.others += 1;
        }
    }

    #[test]
    fn the_settings_are_named_render_and_have_one_toggle_named_vsync() {
        let mut settings = RenderSettings::default();
        assert_eq!(settings.name(), "render");
        let mut fields = Fields::default();
        settings.visit(&mut fields);
        assert_eq!(fields.toggles, [("vsync", true)]);
        assert_eq!(fields.others, 0);
    }

    #[test]
    fn vsync_is_on_by_default() {
        assert!(RenderSettings::default().vsync);
    }

    #[test]
    fn a_visitor_changing_the_toggle_changes_the_settings() {
        struct Flip;
        impl SettingsVisitor for Flip {
            fn toggle(&mut self, _: &'static str, value: &mut bool) {
                *value = !*value;
            }
            fn quality(&mut self, _: &'static str, _: &mut hive_diagnostics::Quality) {}
            fn budget(&mut self, _: hive_diagnostics::Metric, _: &mut std::time::Duration) {}
        }
        let mut settings = RenderSettings::default();
        settings.visit(&mut Flip);
        assert!(!settings.vsync);
    }

    #[test]
    fn vsync_picks_fifo_and_no_vsync_picks_the_automatic_unsynced_mode() {
        assert_eq!(present_mode(true), wgpu::PresentMode::Fifo);
        assert_eq!(present_mode(false), wgpu::PresentMode::AutoNoVsync);
    }
}
