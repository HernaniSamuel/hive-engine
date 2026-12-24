//! How the world's chunks are drawn, and the settings that choose it.
//!
//! [`ChunkDrawing`] is the choice (M3's instanced cubes, or one of `hive-mesh`'s
//! two meshers) and [`ChunkSettings`] is the group of the debug panel that
//! changes it live (contract 4, ADR 0006). The cache in [`super::chunks`]
//! reads both. A world of more than [`MAX_DEBUG_DRAWING_CHUNKS`] chunks is
//! drawn with the culling mesh whatever the settings ask ([`only_culling`]).

use hive_diagnostics::{Settings, SettingsVisitor};
use hive_world::World;

/// The most chunks a world may have for `cubes` and `naive` to draw it. They
/// draw every face of every block, hidden ones included, and a full chunk is
/// 30 MB in `naive`: the 1024 chunks of M6's terrain would need about 16 GB
/// (the M6 plan's prototype). Enough for the handful of chunks of test shapes,
/// which the two modes are there to compare.
pub(super) const MAX_DEBUG_DRAWING_CHUNKS: usize = 8;

/// Whether `world` has too many chunks for any drawing but
/// [`ChunkDrawing::CullingMesh`]: more than [`MAX_DEBUG_DRAWING_CHUNKS`].
pub(super) fn only_culling(world: &World) -> bool {
    // Stops after the ninth chunk, however many there are.
    world.chunks().nth(MAX_DEBUG_DRAWING_CHUNKS).is_some()
}

/// How the chunks of the world are drawn: the three ways M4a has, which give the
/// same picture (a test of `hive` pins it) and differ in what they cost.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChunkDrawing {
    /// One instanced cube per non-air block (M3): the whole box of every block,
    /// hidden faces included.
    Cubes,
    /// `hive-mesh`'s `NaiveMesher`: the geometry of the cubes as one mesh, six
    /// faces for every non-air block.
    NaiveMesh,
    /// `hive-mesh`'s `CullingMesher`: only the faces no opaque block hides. The
    /// default, the one a game wants.
    #[default]
    CullingMesh,
}

impl ChunkDrawing {
    /// The names the panel lists, in the order of [`ChunkDrawing::index`]. One
    /// word each, since the panel shows them in a narrow combo box.
    pub(super) const NAMES: &'static [&'static str] = &["cubes", "naive", "culling"];

    /// The position in [`ChunkDrawing::NAMES`].
    pub(super) const fn index(self) -> usize {
        match self {
            Self::Cubes => 0,
            Self::NaiveMesh => 1,
            Self::CullingMesh => 2,
        }
    }

    /// The drawing at `index` of [`ChunkDrawing::NAMES`], or the default for an
    /// index out of range: a visitor may write any `usize` (contract 4).
    pub(super) fn from_index(index: usize) -> Self {
        match index {
            0 => Self::Cubes,
            1 => Self::NaiveMesh,
            2 => Self::CullingMesh,
            _ => Self::default(),
        }
    }
}

/// The settings of the chunk cache, as the group `chunks` of the debug panel.
///
/// Held by the app loop, which hands them to the cache each frame; not part of
/// `RenderSettings`, because what a mesher does is not the renderer's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ChunkSettings {
    /// How the chunks are drawn.
    pub(super) drawing: ChunkDrawing,
    /// Build every chunk again every frame, as editing a block does to one
    /// chunk, so that the `mesh` time and `render.chunk_uploads` show that cost
    /// steadily.
    pub(super) remesh_every_frame: bool,
}

impl ChunkSettings {
    /// The group's name, by which the panel finds where to say that the
    /// drawing is [`only_culling`].
    pub(super) const NAME: &'static str = "chunks";

    /// The settings that draw chunks as `drawing` and rebuild only what changed.
    pub(super) fn drawing(drawing: ChunkDrawing) -> Self {
        Self {
            drawing,
            remesh_every_frame: false,
        }
    }
}

impl Settings for ChunkSettings {
    fn name(&self) -> &'static str {
        Self::NAME
    }

    fn visit(&mut self, visitor: &mut dyn SettingsVisitor) {
        let mut selected = self.drawing.index();
        visitor.choice("drawing", ChunkDrawing::NAMES, &mut selected);
        self.drawing = ChunkDrawing::from_index(selected);
        visitor.toggle("remesh every frame", &mut self.remesh_every_frame);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hive_diagnostics::Quality;
    use std::ops::RangeInclusive;
    use std::time::Duration;

    const ALL: [ChunkDrawing; 3] = [
        ChunkDrawing::Cubes,
        ChunkDrawing::NaiveMesh,
        ChunkDrawing::CullingMesh,
    ];

    /// Records the fields it is shown, and writes `write` to the choice.
    #[derive(Default)]
    struct Fields {
        choices: Vec<(&'static str, &'static [&'static str], usize)>,
        toggles: Vec<(&'static str, bool)>,
        others: usize,
        write: Option<usize>,
    }

    impl SettingsVisitor for Fields {
        fn toggle(&mut self, label: &'static str, value: &mut bool) {
            self.toggles.push((label, *value));
        }

        fn quality(&mut self, _: &'static str, _: &mut Quality) {
            self.others += 1;
        }

        fn budget(&mut self, _: hive_diagnostics::Metric, _: &mut Duration) {
            self.others += 1;
        }

        fn choice(
            &mut self,
            label: &'static str,
            options: &'static [&'static str],
            selected: &mut usize,
        ) {
            self.choices.push((label, options, *selected));
            if let Some(write) = self.write {
                *selected = write;
            }
        }

        fn slider(&mut self, _: &'static str, _: RangeInclusive<f32>, _: f32, _: &mut f32) {
            self.others += 1;
        }
    }

    #[test]
    fn the_default_is_the_culling_mesh_with_no_remeshing() {
        assert_eq!(ChunkDrawing::default(), ChunkDrawing::CullingMesh);
        let settings = ChunkSettings::default();
        assert_eq!(settings.drawing, ChunkDrawing::CullingMesh);
        assert!(!settings.remesh_every_frame);
    }

    #[test]
    fn the_group_is_named_chunks_and_lists_the_drawing_and_the_toggle() {
        let mut settings = ChunkSettings::default();
        assert_eq!(settings.name(), "chunks");
        let mut fields = Fields::default();
        settings.visit(&mut fields);
        assert_eq!(
            fields.choices,
            [("drawing", ChunkDrawing::NAMES, 2)],
            "the culling mesh is the third option"
        );
        assert_eq!(fields.toggles, [("remesh every frame", false)]);
        assert_eq!(fields.others, 0);
        assert_eq!(ChunkDrawing::NAMES, ["cubes", "naive", "culling"]);
    }

    #[test]
    fn every_index_maps_to_its_drawing_and_back() {
        for (index, drawing) in ALL.into_iter().enumerate() {
            assert_eq!(drawing.index(), index);
            assert_eq!(ChunkDrawing::from_index(index), drawing);
        }
        assert_eq!(ALL.len(), ChunkDrawing::NAMES.len());
    }

    #[test]
    fn an_index_out_of_range_is_the_default_drawing() {
        for index in [3, 100, usize::MAX] {
            assert_eq!(ChunkDrawing::from_index(index), ChunkDrawing::default());
        }
    }

    #[test]
    fn a_visitor_choosing_an_option_changes_the_drawing() {
        for (index, drawing) in ALL.into_iter().enumerate() {
            let mut settings = ChunkSettings::default();
            settings.visit(&mut Fields {
                write: Some(index),
                ..Fields::default()
            });
            assert_eq!(settings.drawing, drawing);
        }
        // An index the panel never writes, but a visitor may.
        let mut settings = ChunkSettings::drawing(ChunkDrawing::Cubes);
        settings.visit(&mut Fields {
            write: Some(99),
            ..Fields::default()
        });
        assert_eq!(settings.drawing, ChunkDrawing::default());
    }

    #[test]
    fn the_settings_that_draw_one_way_do_not_remesh_every_frame() {
        let settings = ChunkSettings::drawing(ChunkDrawing::NaiveMesh);
        assert_eq!(settings.drawing, ChunkDrawing::NaiveMesh);
        assert!(!settings.remesh_every_frame);
    }
}
