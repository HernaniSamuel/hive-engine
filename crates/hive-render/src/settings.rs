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
    /// Draw the twelve edges of each scene chunk's box, 1 px lines in one
    /// color over everything: a debug aid to see where chunks begin and end.
    /// Applies to a [`Renderer`](crate::Renderer) and to an
    /// [`Offscreen`](crate::Offscreen) alike.
    pub chunk_borders: bool,
}

impl Default for RenderSettings {
    /// Vsync on: the one mode every platform has, and no tearing. Chunk
    /// borders on in a debug build, where they help while developing, and off
    /// in a release build, which a player runs.
    fn default() -> Self {
        Self {
            vsync: true,
            chunk_borders: cfg!(debug_assertions),
        }
    }
}

impl Settings for RenderSettings {
    fn name(&self) -> &'static str {
        "render"
    }

    fn visit(&mut self, visitor: &mut dyn SettingsVisitor) {
        visitor.toggle("vsync", &mut self.vsync);
        visitor.toggle("chunk borders", &mut self.chunk_borders);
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

        fn choice(&mut self, _: &'static str, _: &'static [&'static str], _: &mut usize) {
            self.others += 1;
        }
    }

    #[test]
    fn the_settings_are_named_render_and_list_the_toggles_vsync_and_chunk_borders() {
        let mut settings = RenderSettings::default();
        assert_eq!(settings.name(), "render");
        let mut fields = Fields::default();
        settings.visit(&mut fields);
        assert_eq!(
            fields.toggles,
            [("vsync", true), ("chunk borders", cfg!(debug_assertions))]
        );
        assert_eq!(fields.others, 0);
    }

    #[test]
    fn vsync_is_on_by_default_and_the_borders_follow_the_build_profile() {
        let settings = RenderSettings::default();
        assert!(settings.vsync);
        assert_eq!(settings.chunk_borders, cfg!(debug_assertions));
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
            fn choice(&mut self, _: &'static str, _: &'static [&'static str], _: &mut usize) {}
        }
        let mut settings = RenderSettings::default();
        let before = settings;
        settings.visit(&mut Flip);
        assert_eq!(settings.vsync, !before.vsync);
        assert_eq!(settings.chunk_borders, !before.chunk_borders);
    }

    #[test]
    fn vsync_picks_fifo_and_no_vsync_picks_the_automatic_unsynced_mode() {
        assert_eq!(present_mode(true), wgpu::PresentMode::Fifo);
        assert_eq!(present_mode(false), wgpu::PresentMode::AutoNoVsync);
    }
}
