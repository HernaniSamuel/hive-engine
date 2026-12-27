//! How the world's chunks are drawn, and the settings that choose it.
//!
//! [`ChunkDrawing`] is the choice (M3's instanced cubes, or one of `hive-mesh`'s
//! three meshers) and [`ChunkSettings`] is the group of the debug panel that
//! changes it live (contract 4, ADR 0006). The cache in [`super::chunks`]
//! reads both. A large world, one of more than [`MAX_DEBUG_DRAWING_CHUNKS`]
//! chunks ([`is_large`]) or one that streams, draws `cubes` and `naive` as
//! `greedy` ([`ChunkDrawing::in_large_world`]).

use hive_diagnostics::{Settings, SettingsVisitor};
use hive_mesh::{BinaryGreedyMesher, CullingMesher, Mesher, NaiveMesher};
use hive_world::World;

/// The most chunks a world may have for `cubes` and `naive` to draw it. They
/// draw every face of every block, hidden ones included, and a full chunk is
/// 30 MB in `naive`: the 1024 chunks of M6's terrain would need about 16 GB
/// (the M6 plan's prototype). Enough for the handful of chunks of test shapes,
/// which the two modes are there to compare.
pub(super) const MAX_DEBUG_DRAWING_CHUNKS: usize = 8;

/// Whether `world` has too many chunks for `cubes` and `naive`: more than
/// [`MAX_DEBUG_DRAWING_CHUNKS`].
pub(super) fn is_large(world: &World) -> bool {
    // Stops after the ninth chunk, however many there are.
    world.chunks().nth(MAX_DEBUG_DRAWING_CHUNKS).is_some()
}

/// How the chunks of the world are drawn: M3's cubes and the three meshes,
/// which give the same picture (a test of `hive` pins it) and differ in what
/// they cost.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChunkDrawing {
    /// One instanced cube per non-air block (M3): the whole box of every block,
    /// hidden faces included.
    Cubes,
    /// `hive-mesh`'s `NaiveMesher`: the geometry of the cubes as one mesh, six
    /// faces for every non-air block.
    NaiveMesh,
    /// `hive-mesh`'s `CullingMesher`: only the faces no opaque block hides, one
    /// square each.
    CullingMesh,
    /// `hive-mesh`'s `BinaryGreedyMesher`: the faces of the culling mesh, with
    /// neighbouring ones that look the same merged into rectangles (ADR 0039).
    /// The default, the one a game wants.
    #[default]
    GreedyMesh,
}

impl ChunkDrawing {
    /// The names the panel lists, in the order of [`ChunkDrawing::index`]. One
    /// word each, since the panel shows them in a narrow combo box.
    pub(super) const NAMES: &'static [&'static str] = &["cubes", "naive", "culling", "greedy"];

    /// The position in [`ChunkDrawing::NAMES`].
    pub(super) const fn index(self) -> usize {
        match self {
            Self::Cubes => 0,
            Self::NaiveMesh => 1,
            Self::CullingMesh => 2,
            Self::GreedyMesh => 3,
        }
    }

    /// The drawing at `index` of [`ChunkDrawing::NAMES`], or the default for an
    /// index out of range: a visitor may write any `usize` (contract 4).
    pub(super) fn from_index(index: usize) -> Self {
        match index {
            0 => Self::Cubes,
            1 => Self::NaiveMesh,
            2 => Self::CullingMesh,
            3 => Self::GreedyMesh,
            _ => Self::default(),
        }
    }

    /// What this drawing is in a large or a streamed world: `culling` stays,
    /// and the rest become `greedy`, since `cubes` and `naive` draw every face
    /// and would not fit in memory.
    pub(super) const fn in_large_world(self) -> Self {
        match self {
            Self::CullingMesh => Self::CullingMesh,
            Self::Cubes | Self::NaiveMesh | Self::GreedyMesh => Self::GreedyMesh,
        }
    }

    /// The mesher that makes this drawing's meshes; `None` for `cubes`, which
    /// has none.
    pub(super) fn mesher(self) -> Option<&'static dyn Mesher> {
        match self {
            Self::Cubes => None,
            Self::NaiveMesh => Some(&NaiveMesher),
            Self::CullingMesh => Some(&CullingMesher),
            Self::GreedyMesh => Some(&BinaryGreedyMesher),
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
    /// world draws the choice as another ([`ChunkDrawing::in_large_world`]).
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
    use hive_diagnostics::Slider;
    use std::time::Duration;

    const ALL: [ChunkDrawing; 4] = [
        ChunkDrawing::Cubes,
        ChunkDrawing::NaiveMesh,
        ChunkDrawing::CullingMesh,
        ChunkDrawing::GreedyMesh,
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

        fn slider(&mut self, _: &Slider, _: &mut f32) {
            self.others += 1;
        }
    }

    #[test]
    fn the_default_is_the_greedy_mesh_with_no_remeshing() {
        assert_eq!(ChunkDrawing::default(), ChunkDrawing::GreedyMesh);
        let settings = ChunkSettings::default();
        assert_eq!(settings.drawing, ChunkDrawing::GreedyMesh);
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
            [("drawing", ChunkDrawing::NAMES, 3)],
            "the greedy mesh is the fourth option"
        );
        assert_eq!(fields.toggles, [("remesh every frame", false)]);
        assert_eq!(fields.others, 0);
        assert_eq!(ChunkDrawing::NAMES, ["cubes", "naive", "culling", "greedy"]);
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
        for index in [4, 100, usize::MAX] {
            assert_eq!(ChunkDrawing::from_index(index), ChunkDrawing::default());
        }
    }

    #[test]
    fn a_large_world_keeps_culling_and_draws_the_rest_as_greedy() {
        let large = ALL.map(ChunkDrawing::in_large_world);
        let [greedy, culling] = [ChunkDrawing::GreedyMesh, ChunkDrawing::CullingMesh];
        assert_eq!(large, [greedy, greedy, culling, greedy]);
    }

    #[test]
    fn every_drawing_but_cubes_has_the_mesher_of_its_name() {
        let names = ALL.map(|drawing| drawing.mesher().map(Mesher::name));
        assert_eq!(
            names,
            [None, Some("naive"), Some("culling"), Some("greedy")]
        );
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
