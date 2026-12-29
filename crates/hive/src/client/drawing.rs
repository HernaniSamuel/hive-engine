//! How the world's chunks are drawn, and the settings that choose it.
//!
//! [`ChunkDrawing`] is the choice (M3's instanced cubes, or one of `hive-mesh`'s
//! three meshers) and [`ChunkSettings`] is the group of the debug panel that
//! changes it live (contract 4, ADR 0006). The cache in [`super::chunks`]
//! reads both. A large world, one of more than [`MAX_DEBUG_DRAWING_CHUNKS`]
//! chunks ([`is_large`]), and one that streams cannot draw everything, so the
//! settings offer only what the world can ([`WorldKind`]): the panel lists no
//! other, a pick no longer offered becomes the default
//! ([`ChunkSettings::offer`]), and one given by name at the start is an error
//! ([`check_given`]).

use hive_diagnostics::{Settings, SettingsVisitor};
use hive_mesh::{BinaryGreedyMesher, CullingMesher, Mesher, NaiveMesher};
use hive_world::World;

use super::values::{Values, field_name};
use crate::WorldState;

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

/// The label of the field of the drawing, which also names it in text.
const DRAWING: &str = "drawing";

/// The label of the field of the remeshing.
const REMESH: &str = "remesh every frame";

/// What of a world limits what it can draw.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum WorldKind {
    /// Few enough chunks to be drawn in every way.
    #[default]
    Small,
    /// More than [`MAX_DEBUG_DRAWING_CHUNKS`] chunks: no `cubes`, no `naive`.
    Large,
    /// A streamed world, meshed by jobs: no `cubes`, no `naive` and no
    /// remeshing every frame.
    Streamed,
}

impl WorldKind {
    /// The kind of `world` as it is now. Known once the game has run a tick,
    /// which is where a world is built or asked to stream.
    pub(super) fn of(world: &WorldState) -> Self {
        if world.stream_center().is_some() {
            Self::Streamed
        } else if is_large(world.inner()) {
            Self::Large
        } else {
            Self::Small
        }
    }

    /// Where the drawings this world offers start in [`ChunkDrawing::NAMES`]:
    /// `culling` and `greedy` are its last two.
    const fn first_drawing(self) -> usize {
        match self {
            Self::Small => 0,
            Self::Large | Self::Streamed => ChunkDrawing::CullingMesh.index(),
        }
    }

    /// Why a drawing or the remeshing is not offered, to start a message.
    fn description(self) -> String {
        match self {
            Self::Small => "a small world".to_owned(),
            Self::Large => format!("a world of more than {MAX_DEBUG_DRAWING_CHUNKS} chunks"),
            Self::Streamed => "a streamed world".to_owned(),
        }
    }
}

/// Refuses a value of `values`, given before the world was known, that a world
/// of `kind` does not offer. The remeshing's `off` is what a streamed world
/// does anyway, so it is accepted.
///
/// # Errors
///
/// What is wrong, naming the value and saying what the world does.
pub(super) fn check_given(values: &Values, kind: WorldKind) -> Result<(), String> {
    let drawing = field_name(ChunkSettings::NAME, DRAWING);
    let remesh = field_name(ChunkSettings::NAME, REMESH);
    let offered = &ChunkDrawing::NAMES[kind.first_drawing()..];
    for (name, text) in values.iter() {
        let expected = if name == drawing && !offered.contains(&text) {
            format!("draws only {}", offered.join(" or "))
        } else if name == remesh && kind == WorldKind::Streamed && text != "off" {
            "does not remesh every frame".to_owned()
        } else {
            continue;
        };
        return Err(format!(
            "cannot set {name}={text}: {} {expected}",
            kind.description()
        ));
    }
    Ok(())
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
    /// What the world can draw, as last told ([`offer`](Self::offer)): what
    /// the panel lists.
    kind: WorldKind,
}

impl ChunkSettings {
    /// The group's name.
    pub(super) const NAME: &'static str = "chunks";

    /// The settings that draw chunks as `drawing` and rebuild only what changed.
    pub(super) fn drawing(drawing: ChunkDrawing) -> Self {
        Self {
            drawing,
            remesh_every_frame: false,
            kind: WorldKind::Small,
        }
    }

    /// Takes what the world can draw, before the panel shows the settings and
    /// the cache reads them. A pick it does not offer is replaced for good by
    /// the default: `cubes` and `naive` by `greedy`, the remeshing of a
    /// streamed world by off.
    pub(super) fn offer(&mut self, kind: WorldKind) {
        self.kind = kind;
        if kind != WorldKind::Small {
            self.drawing = self.drawing.in_large_world();
        }
        if kind == WorldKind::Streamed {
            self.remesh_every_frame = false;
        }
    }
}

impl Settings for ChunkSettings {
    fn name(&self) -> &'static str {
        Self::NAME
    }

    fn visit(&mut self, visitor: &mut dyn SettingsVisitor) {
        // The visitor counts among the offered options only.
        let first = self.kind.first_drawing();
        let mut selected = self.drawing.index().saturating_sub(first);
        visitor.choice(DRAWING, &ChunkDrawing::NAMES[first..], &mut selected);
        self.drawing = ChunkDrawing::from_index(selected.saturating_add(first));
        if self.kind != WorldKind::Streamed {
            visitor.toggle(REMESH, &mut self.remesh_every_frame);
        }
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

    /// What the group lists to a world of `kind`, as picked `drawing`.
    fn listed(kind: WorldKind, write: Option<usize>) -> (ChunkSettings, Fields) {
        let mut settings = ChunkSettings::default();
        settings.offer(kind);
        let mut fields = Fields {
            write,
            ..Fields::default()
        };
        settings.visit(&mut fields);
        (settings, fields)
    }

    #[test]
    fn a_small_world_is_offered_every_drawing_and_the_remeshing() {
        let (_, fields) = listed(WorldKind::Small, None);
        assert_eq!(fields.choices, [("drawing", ChunkDrawing::NAMES, 3)]);
        assert_eq!(fields.toggles, [("remesh every frame", false)]);
    }

    #[test]
    fn a_large_world_is_offered_culling_greedy_and_the_remeshing() {
        let (_, fields) = listed(WorldKind::Large, None);
        let offered: &[&str] = &["culling", "greedy"];
        assert_eq!(fields.choices, [("drawing", offered, 1)]);
        assert_eq!(fields.toggles, [("remesh every frame", false)]);
    }

    #[test]
    fn a_streamed_world_is_offered_culling_and_greedy_only() {
        let (_, fields) = listed(WorldKind::Streamed, None);
        let offered: &[&str] = &["culling", "greedy"];
        assert_eq!(fields.choices, [("drawing", offered, 1)]);
        assert_eq!(fields.toggles, []);
    }

    #[test]
    fn a_pick_among_the_offered_is_the_drawing_of_that_name() {
        for kind in [WorldKind::Large, WorldKind::Streamed] {
            for (index, drawing) in [ChunkDrawing::CullingMesh, ChunkDrawing::GreedyMesh]
                .into_iter()
                .enumerate()
            {
                assert_eq!(listed(kind, Some(index)).0.drawing, drawing);
            }
            for index in [2, usize::MAX] {
                assert_eq!(
                    listed(kind, Some(index)).0.drawing,
                    ChunkDrawing::GreedyMesh
                );
            }
        }
    }

    #[test]
    fn a_pick_no_longer_offered_is_replaced_for_good() {
        for drawing in ALL {
            for kind in [WorldKind::Small, WorldKind::Large, WorldKind::Streamed] {
                let mut settings = ChunkSettings {
                    remesh_every_frame: true,
                    ..ChunkSettings::drawing(drawing)
                };
                settings.offer(kind);
                let small = kind == WorldKind::Small;
                let wanted = if small {
                    drawing
                } else {
                    drawing.in_large_world()
                };
                assert_eq!(settings.drawing, wanted, "{kind:?}");
                assert_eq!(settings.remesh_every_frame, kind != WorldKind::Streamed);
                // A small world again does not bring the pick back.
                settings.offer(WorldKind::Small);
                assert_eq!(settings.drawing, wanted);
                assert_eq!(settings.remesh_every_frame, kind != WorldKind::Streamed);
            }
        }
    }

    #[test]
    fn a_value_given_that_the_world_does_not_offer_is_refused_by_name() {
        let check = |values: &str, kind| check_given(&values.parse().unwrap(), kind);
        for values in [
            "chunks.drawing=cubes",
            "chunks.drawing=naive",
            "chunks.remesh_every_frame=on",
        ] {
            assert_eq!(check(values, WorldKind::Small), Ok(()));
            let error = check(values, WorldKind::Streamed).unwrap_err();
            assert!(error.contains(values), "{error}");
            assert!(error.contains("a streamed world"), "{error}");
        }
        let error = check("chunks.drawing=naive", WorldKind::Large).unwrap_err();
        assert_eq!(
            error,
            "cannot set chunks.drawing=naive: a world of more than 8 chunks draws only \
             culling or greedy"
        );
        assert_eq!(
            check("chunks.remesh_every_frame=on", WorldKind::Large),
            Ok(())
        );
        let fine = "render.textures=off,chunks.drawing=culling,chunks.remesh_every_frame=off";
        assert_eq!(check(fine, WorldKind::Streamed), Ok(()));
    }

    #[test]
    fn the_settings_that_draw_one_way_do_not_remesh_every_frame() {
        let settings = ChunkSettings::drawing(ChunkDrawing::NaiveMesh);
        assert_eq!(settings.drawing, ChunkDrawing::NaiveMesh);
        assert!(!settings.remesh_every_frame);
    }
}
