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
    /// Draw the edges of every visible triangle over its face, in every kind of
    /// chunk drawing, loose cubes included: a debug aid to see the geometry
    /// the renderer is given. Off by default in every build profile.
    pub wireframe: Wireframe,
    /// Show the textures of the block faces that have one. Off, every face
    /// shows its flat color, as a block without textures always does. On by
    /// default in every build profile.
    pub textures: bool,
}

/// How the edges of the triangles are drawn over the scene's faces
/// ([`RenderSettings::wireframe`]).
///
/// The edges are those of the quads `hive-mesh` makes and of the cubes' faces
/// (two triangles each, sharing a diagonal), so a square face shows its four
/// sides and the diagonal. They rely on the quad invariant of
/// [`ChunkMesh`](hive_mesh::ChunkMesh): a geometry that is not quads needs
/// another way to find its edges.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Wireframe {
    /// No edges: the faces as they are lit.
    #[default]
    Off,
    /// The edges of every visible triangle, black, on its face.
    On,
    /// `On`, and the edges of the faces hidden behind others too, in grey: the
    /// geometry each chunk drawing makes, hidden faces included (the naive
    /// mesh's faces between blocks show, the culling mesh's do not).
    XRay,
}

impl Wireframe {
    /// The names the panel lists, in the order of [`Wireframe::index`].
    pub(crate) const NAMES: &'static [&'static str] = &["off", "on", "x-ray"];

    /// The position in [`Wireframe::NAMES`].
    pub(crate) const fn index(self) -> usize {
        match self {
            Self::Off => 0,
            Self::On => 1,
            Self::XRay => 2,
        }
    }

    /// The choice at `index` of [`Wireframe::NAMES`], or `Off` for an index out
    /// of range: a visitor may write any `usize` (contract 4).
    pub(crate) fn from_index(index: usize) -> Self {
        match index {
            1 => Self::On,
            2 => Self::XRay,
            _ => Self::Off,
        }
    }
}

impl Default for RenderSettings {
    /// Vsync on: the one mode every platform has, and no tearing. Chunk
    /// borders on in a debug build, where they help while developing, and off
    /// in a release build, which a player runs. The wireframe off: a debug view
    /// turned on by hand, in every profile. Textures on: they are the picture
    /// the game declared.
    fn default() -> Self {
        Self {
            vsync: true,
            chunk_borders: cfg!(debug_assertions),
            wireframe: Wireframe::Off,
            textures: true,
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
        let mut selected = self.wireframe.index();
        visitor.choice("wireframe", Wireframe::NAMES, &mut selected);
        self.wireframe = Wireframe::from_index(selected);
        visitor.toggle("textures", &mut self.textures);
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
    use std::ops::RangeInclusive;

    use super::*;

    /// Records the fields it is shown.
    #[derive(Default)]
    struct Fields {
        toggles: Vec<(&'static str, bool)>,
        choices: Vec<(&'static str, &'static [&'static str], usize)>,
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

        fn choice(
            &mut self,
            label: &'static str,
            options: &'static [&'static str],
            selected: &mut usize,
        ) {
            self.choices.push((label, options, *selected));
        }

        fn slider(&mut self, _: &'static str, _: RangeInclusive<f32>, _: f32, _: &mut f32) {
            self.others += 1;
        }
    }

    #[test]
    fn the_settings_are_named_render_and_list_their_toggles_and_the_wireframe_choice() {
        let mut settings = RenderSettings::default();
        assert_eq!(settings.name(), "render");
        let mut fields = Fields::default();
        settings.visit(&mut fields);
        assert_eq!(
            fields.toggles,
            [
                ("vsync", true),
                ("chunk borders", cfg!(debug_assertions)),
                ("textures", true)
            ]
        );
        assert_eq!(
            fields.choices,
            [("wireframe", &["off", "on", "x-ray"][..], 0)]
        );
        assert_eq!(fields.others, 0);
    }

    #[test]
    fn the_wireframe_is_off_by_default_in_every_profile() {
        assert_eq!(RenderSettings::default().wireframe, Wireframe::Off);
    }

    #[test]
    fn a_choice_index_out_of_range_is_off_and_the_names_round_trip() {
        // A visitor that writes a wild index.
        struct Wild;
        impl SettingsVisitor for Wild {
            fn toggle(&mut self, _: &'static str, _: &mut bool) {}
            fn quality(&mut self, _: &'static str, _: &mut hive_diagnostics::Quality) {}
            fn budget(&mut self, _: hive_diagnostics::Metric, _: &mut std::time::Duration) {}
            fn choice(&mut self, _: &'static str, _: &'static [&'static str], index: &mut usize) {
                *index = 99;
            }
            fn slider(&mut self, _: &'static str, _: RangeInclusive<f32>, _: f32, _: &mut f32) {}
        }
        for (index, name) in Wireframe::NAMES.iter().enumerate() {
            assert_eq!(Wireframe::from_index(index).index(), index, "{name}");
        }
        assert_eq!(Wireframe::from_index(1), Wireframe::On);
        assert_eq!(Wireframe::from_index(2), Wireframe::XRay);
        assert_eq!(Wireframe::from_index(3), Wireframe::Off);
        assert_eq!(Wireframe::from_index(usize::MAX), Wireframe::Off);

        // Through the settings.
        let mut settings = RenderSettings {
            wireframe: Wireframe::On,
            ..RenderSettings::default()
        };
        settings.visit(&mut Wild);
        assert_eq!(settings.wireframe, Wireframe::Off);
    }

    #[test]
    fn a_visitor_choosing_on_or_x_ray_sets_the_wireframe() {
        struct Pick(usize);
        impl SettingsVisitor for Pick {
            fn toggle(&mut self, _: &'static str, _: &mut bool) {}
            fn quality(&mut self, _: &'static str, _: &mut hive_diagnostics::Quality) {}
            fn budget(&mut self, _: hive_diagnostics::Metric, _: &mut std::time::Duration) {}
            fn choice(&mut self, _: &'static str, _: &'static [&'static str], index: &mut usize) {
                *index = self.0;
            }
            fn slider(&mut self, _: &'static str, _: RangeInclusive<f32>, _: f32, _: &mut f32) {}
        }
        let mut settings = RenderSettings::default();
        settings.visit(&mut Pick(1));
        assert_eq!(settings.wireframe, Wireframe::On);
        settings.visit(&mut Pick(2));
        assert_eq!(settings.wireframe, Wireframe::XRay);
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
            fn slider(&mut self, _: &'static str, _: RangeInclusive<f32>, _: f32, _: &mut f32) {}
        }
        let mut settings = RenderSettings::default();
        let before = settings;
        settings.visit(&mut Flip);
        assert_eq!(settings.vsync, !before.vsync);
        assert_eq!(settings.chunk_borders, !before.chunk_borders);
        assert_eq!(settings.textures, !before.textures);
    }

    #[test]
    fn vsync_picks_fifo_and_no_vsync_picks_the_automatic_unsynced_mode() {
        assert_eq!(present_mode(true), wgpu::PresentMode::Fifo);
        assert_eq!(present_mode(false), wgpu::PresentMode::AutoNoVsync);
    }
}
