//! The map of a streamed world's columns: a square per column around the
//! centre, colored by how far it has got, in a window of its own in the
//! top-right corner.
//!
//! [`ColumnMap::new`] reads the world and the chunk cache into plain data and
//! [`show`] draws it, so that both are tested with no window. It is shown and
//! hidden with the debug panel, which runs it ([`debug`](super::debug)). It is
//! seen from above and not in the 3D view, where a column that is not loaded
//! has nothing to color; and it is not inside the panel, which would have to
//! be scrolled to it.

use std::collections::BTreeSet;

use hive_render::egui::{self, Align2, Color32, Rect, Sense, Stroke, StrokeKind, Vec2, vec2};

use super::chunks::ChunkCache;

/// A column's square, in points.
const SQUARE: f32 = 6.0;

/// From one square to the next, in points: a gap of one point keeps two
/// columns of a color apart. At the sandbox's largest view distance, 16, the
/// map is then 259 points wide.
const PITCH: f32 = SQUARE + 1.0;

/// The radius of the dot on a column that holds edits, in points: it leaves the
/// square's color around it.
const DOT_RADIUS: f32 = 1.5;

/// Not loaded and no job for it.
const WAITING: Color32 = Color32::from_rgb(96, 96, 96);
/// Not loaded, being generated.
const GENERATING: Color32 = Color32::from_rgb(232, 120, 24);
/// Loaded, with a chunk that has no mesh yet.
const NOT_MESHED: Color32 = Color32::from_rgb(232, 216, 48);
/// Loaded, with every chunk drawn.
const DRAWN: Color32 = Color32::from_rgb(48, 176, 72);
/// The dot of a column with edits, and the outline of the centre's.
const MARK: Color32 = Color32::WHITE;

/// How far a column has got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Waiting,
    Generating,
    NotMeshed,
    Drawn,
}

impl State {
    /// In the order a column goes through them, which is the legend's.
    const ALL: [Self; 4] = [
        Self::Waiting,
        Self::Generating,
        Self::NotMeshed,
        Self::Drawn,
    ];

    fn color(self) -> Color32 {
        match self {
            Self::Waiting => WAITING,
            Self::Generating => GENERATING,
            Self::NotMeshed => NOT_MESHED,
            Self::Drawn => DRAWN,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Generating => "generating",
            Self::NotMeshed => "loaded, not meshed",
            Self::Drawn => "drawn",
        }
    }
}

/// One column of the map.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cell {
    /// In chunks from the centre's column: x, then z.
    offset: [i32; 2],
    state: State,
    edited: bool,
}

/// What the map shows: the columns within `radius + 2` of the centre of a
/// streamed world.
#[derive(Debug)]
pub(super) struct ColumnMap {
    /// The largest offset on either axis: `radius + 2`.
    reach: u32,
    cells: Vec<Cell>,
}

impl ColumnMap {
    /// The map of `world` as `cache` draws it, or `None` if the world does not
    /// stream.
    ///
    /// A loaded column is drawn when every chunk it has in the world has
    /// geometry in the cache, even one that is out of date: a stale column, or
    /// one of the outer ring that was meshed when it was nearer, is on the
    /// screen. A column of air alone has nothing to wait for.
    pub(super) fn new(world: &crate::World, cache: &ChunkCache) -> Option<Self> {
        let (reach, statuses) = world.column_statuses()?;
        let unmeshed: BTreeSet<_> = world
            .inner()
            .chunks()
            .filter(|&(pos, _)| !cache.holds(pos))
            .map(|(pos, _)| pos.column())
            .collect();
        let cells = statuses
            .into_iter()
            .map(|status| Cell {
                offset: status.offset,
                state: match (status.loaded, status.generating) {
                    (true, _) if unmeshed.contains(&status.column) => State::NotMeshed,
                    (true, _) => State::Drawn,
                    (false, true) => State::Generating,
                    (false, false) => State::Waiting,
                },
                edited: status.edited,
            })
            .collect();
        Some(Self { reach, cells })
    }
}

/// Draws the map and its legend into `ctx`, in the top-right corner: north
/// (−Z) up and east (+X) to the right, the centre's column outlined.
pub(super) fn show(ctx: &egui::Context, map: &ColumnMap) {
    egui::Window::new("Columns")
        .anchor(Align2::RIGHT_TOP, [-8.0, 8.0])
        .resizable(false)
        .collapsible(false)
        .show(ctx, |ui| {
            grid(ui, map);
            for state in State::ALL {
                legend(ui, state.name(), |painter, square| {
                    painter.rect_filled(square, 0.0, state.color());
                });
            }
            legend(ui, "edited", |painter, square| {
                painter.rect_filled(square, 0.0, DRAWN);
                painter.circle_filled(square.center(), DOT_RADIUS, MARK);
            });
        });
}

/// The squares of the columns.
fn grid(ui: &mut egui::Ui, map: &ColumnMap) {
    let reach = map.reach as f32;
    let side = (2.0 * reach + 1.0) * PITCH;
    let (area, _) = ui.allocate_exact_size(Vec2::splat(side), Sense::hover());
    let painter = ui.painter();
    for cell in &map.cells {
        let [x, z] = cell.offset.map(|offset| offset as f32);
        let corner = area.min + vec2(x + reach, z + reach) * PITCH;
        let square = Rect::from_min_size(corner, Vec2::splat(SQUARE));
        painter.rect_filled(square, 0.0, cell.state.color());
        if cell.offset == [0, 0] {
            let outline = Stroke::new(1.0, MARK);
            painter.rect_stroke(square, 0.0, outline, StrokeKind::Outside);
        }
        if cell.edited {
            painter.circle_filled(square.center(), DOT_RADIUS, MARK);
        }
    }
}

/// A line of the legend: a sample square, painted by `paint`, and `name`.
fn legend(ui: &mut egui::Ui, name: &str, paint: impl FnOnce(&egui::Painter, Rect)) {
    ui.horizontal(|ui| {
        let (square, _) = ui.allocate_exact_size(Vec2::splat(SQUARE), Sense::hover());
        paint(ui.painter(), square);
        ui.label(name);
    });
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use hive_diagnostics::Metrics;
    use hive_jobs::Jobs;
    use hive_render::egui::{Pos2, RawInput, Shape};
    use hive_world::{BlockId, BlockProperties, RegistryBuilder, WorldPos};

    use super::*;
    use crate::client::drawing::ChunkSettings;
    use crate::{StreamArea, TerrainDef, WorldGenDef};

    /// The view distance of the tests: the map reaches 4 chunks.
    const RADIUS: u32 = 2;

    /// A streamed world of solid chunks, one layer, and its cache, on two
    /// inline pools, so that a test decides when a column is generated and when
    /// a chunk is meshed.
    struct Fixture {
        world_jobs: Jobs,
        mesh_jobs: Jobs,
        world: crate::World,
        cache: ChunkCache,
        rock: BlockId,
    }

    impl Fixture {
        fn new() -> Self {
            let mut builder = RegistryBuilder::new();
            let properties = BlockProperties {
                color: [0.5; 3],
                opaque: true,
                textures: None,
            };
            let rock = builder
                .register("test:rock", properties)
                .expect("a new name");
            let registry = builder.build();
            let world_jobs = Jobs::inline();
            let mesh_jobs = Jobs::inline();
            let cache = ChunkCache::new(&registry, &mesh_jobs);
            Self {
                world: crate::World::new(registry, &world_jobs),
                world_jobs,
                mesh_jobs,
                cache,
                rock,
            }
        }

        /// A tick that asks for the area around the column of chunks `(x, 0)`.
        fn tick(&mut self, x: i32) {
            self.tick_seeded(x, 1);
        }

        /// [`tick`](Self::tick) with the terrain of `seed`: another one leaves
        /// what is loaded stale.
        fn tick_seeded(&mut self, x: i32, seed: u64) {
            let rock = self.rock;
            // Flat terrain far above the layer: every chunk is full.
            let def = WorldGenDef {
                seed,
                terrain: TerrainDef {
                    base_height: 1000.0,
                    amplitude: 0.0,
                    wavelength: 64.0,
                    octaves: 1,
                    roughness: 0.5,
                    soil_depth: 1,
                    surface: rock,
                    soil: rock,
                    rock,
                },
            };
            let area = StreamArea {
                center: WorldPos::new(i64::from(x) * 32 + 1, 0, 1),
                radius: RADIUS,
                layers: [0, 0],
            };
            self.world.receive_columns();
            self.world.stream(&def, &area).expect("valid");
            self.world.update_stream();
        }

        /// Loads and meshes everything around the column `(x, 0)`.
        fn load(&mut self, x: i32) {
            self.tick(x);
            self.world.finish_loading();
            self.cache
                .finish(&self.world, ChunkSettings::default(), &mut Metrics::new());
        }

        fn map(&self) -> ColumnMap {
            ColumnMap::new(&self.world, &self.cache).expect("streaming")
        }
    }

    fn cell(map: &ColumnMap, x: i32, z: i32) -> Cell {
        *map.cells
            .iter()
            .find(|cell| cell.offset == [x, z])
            .unwrap_or_else(|| panic!("no column ({x}, {z})"))
    }

    fn squared(cell: &Cell) -> i32 {
        cell.offset.iter().map(|o| o * o).sum()
    }

    #[test]
    fn there_is_no_map_without_a_stream() {
        let mut f = Fixture::new();
        assert!(ColumnMap::new(&f.world, &f.cache).is_none());
        f.world
            .set_block(WorldPos::new(1, 1, 1), f.rock)
            .expect("loaded everywhere");
        assert!(ColumnMap::new(&f.world, &f.cache).is_none());
    }

    #[test]
    fn a_column_is_generating_while_it_has_a_job_and_waiting_without_one() {
        let mut f = Fixture::new();
        f.tick(0);
        let map = f.map();
        assert_eq!(map.reach, 4);
        // The 49 columns within 4 chunks; jobs for the 29 within 3.
        assert_eq!(map.cells.len(), 49);
        for c in &map.cells {
            let expected = if squared(c) <= 9 {
                State::Generating
            } else {
                State::Waiting
            };
            assert_eq!((c.state, c.edited), (expected, false), "{:?}", c.offset);
        }
    }

    #[test]
    fn a_loaded_column_is_not_meshed_until_the_cache_has_its_chunks() {
        let mut f = Fixture::new();
        f.tick(0);
        // The nearest job is the centre's.
        assert!(f.world_jobs.run_one());
        f.tick(0);
        assert_eq!(cell(&f.map(), 0, 0).state, State::NotMeshed);
        assert_eq!(cell(&f.map(), 1, 0).state, State::Generating);

        f.load(0);
        let map = f.map();
        for c in &map.cells {
            // Meshed within 2 chunks and their neighbours; the ring loaded
            // around lacks neighbours of its own.
            let expected = match c.offset {
                [x, z] if squared(c) <= 9 && (x.abs().max(z.abs()) < 2 || squared(c) == 4) => {
                    State::Drawn
                }
                _ if squared(c) <= 9 => State::NotMeshed,
                _ => State::Waiting,
            };
            assert_eq!(c.state, expected, "{:?}", c.offset);
        }
    }

    #[test]
    fn a_drawn_column_stays_drawn_while_its_new_mesh_is_made() {
        let mut f = Fixture::new();
        f.load(0);
        f.world
            .set_block(WorldPos::new(5, 31, 5), BlockId::AIR)
            .expect("loaded");
        f.cache
            .update(&f.world, ChunkSettings::default(), &mut Metrics::new());
        assert_eq!(cell(&f.map(), 0, 0).state, State::Drawn);
        f.mesh_jobs.run_pending(Duration::MAX);
    }

    #[test]
    fn a_column_being_regenerated_keeps_the_color_of_what_is_loaded() {
        let mut f = Fixture::new();
        f.load(0);
        // Its job is not run: the old chunks stay loaded and drawn.
        f.tick_seeded(0, 2);
        let (_, statuses) = f.world.column_statuses().expect("streaming");
        let centre = statuses
            .iter()
            .find(|status| status.offset == [0, 0])
            .expect("the centre");
        assert!(centre.loaded && centre.generating);
        assert_eq!(cell(&f.map(), 0, 0).state, State::Drawn);
    }

    #[test]
    fn a_column_with_edits_has_a_dot_loaded_or_kept() {
        let mut f = Fixture::new();
        f.load(0);
        assert!(f.map().cells.iter().all(|c| !c.edited));
        f.world
            .set_block(WorldPos::new(5, 5, 5), BlockId::AIR)
            .expect("loaded");
        let map = f.map();
        assert!(cell(&map, 0, 0).edited);
        assert_eq!(map.cells.iter().filter(|c| c.edited).count(), 1);

        // Left far behind, then back to the edge of the map, where the column
        // is not asked for: its edit is kept.
        f.load(20);
        assert!(f.map().cells.iter().all(|c| !c.edited));
        f.tick(4);
        let edited = cell(&f.map(), -4, 0);
        assert_eq!((edited.state, edited.edited), (State::Waiting, true));
    }

    /// The squares of `color` that the map drew, and the centres of its dots.
    fn drawn(map: &ColumnMap, color: Color32) -> (Vec<Rect>, Vec<Pos2>) {
        fn walk(shape: &Shape, color: Color32, squares: &mut Vec<Rect>, dots: &mut Vec<Pos2>) {
            match shape {
                Shape::Rect(rect) if rect.fill == color => squares.push(rect.rect),
                Shape::Circle(circle) if circle.fill == MARK => dots.push(circle.center),
                Shape::Vec(shapes) => shapes
                    .iter()
                    .for_each(|shape| walk(shape, color, squares, dots)),
                _ => {}
            }
        }
        let ctx = egui::Context::default();
        // A window fading in would tint the shapes.
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        // egui only lays a new window out in its first frame.
        let [_, output] = [(); 2].map(|()| {
            let mut output = ctx.run_ui(RawInput::default(), |ui| show(ui.ctx(), map));
            output.textures_delta.clear();
            output
        });
        let (mut squares, mut dots) = (Vec::new(), Vec::new());
        for clipped in &output.shapes {
            walk(&clipped.shape, color, &mut squares, &mut dots);
        }
        (squares, dots)
    }

    #[test]
    fn north_is_up_and_each_state_has_its_color() {
        let cells = [
            ([0, 0], State::Waiting, false),
            ([0, -1], State::Generating, false),
            ([1, 0], State::NotMeshed, false),
            ([0, 1], State::Drawn, true),
        ];
        let map = ColumnMap {
            reach: 1,
            cells: cells
                .map(|(offset, state, edited)| Cell {
                    offset,
                    state,
                    edited,
                })
                .to_vec(),
        };
        // The column's square is the first of its color; the legend's follow.
        let square = |color| drawn(&map, color).0[0];
        let centre = square(WAITING);
        assert_eq!(centre.size(), Vec2::splat(SQUARE));
        assert_eq!(square(GENERATING).min - centre.min, vec2(0.0, -PITCH));
        assert_eq!(square(NOT_MESHED).min - centre.min, vec2(PITCH, 0.0));
        let south = square(DRAWN);
        assert_eq!(south.min - centre.min, vec2(0.0, PITCH));
        // A dot on the edited column, and the legend's.
        let dots = drawn(&map, DRAWN).1;
        assert_eq!(dots.len(), 2);
        assert_eq!(dots[0], south.center());
    }
}
