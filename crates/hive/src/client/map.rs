//! The map of a streamed world: a square per chunk of two slices through the
//! centre's chunk, seen from above and from the side (ADR 0025), colored by
//! how far it has got, in a window of its own at the right of the screen.
//!
//! [`ChunkMap::new`] reads the world and the chunk cache into plain data and
//! [`show`] draws it, so that both are tested with no window. It is shown and
//! hidden with the debug panel, which runs it ([`debug`](super::debug)) and
//! says where it stands ([`map_place`](super::panel::map_place)). It is
//! flat and not in the 3D view, where a chunk that is not loaded has nothing
//! to color; and it is not inside the panel, which would have to be scrolled
//! to it.

use hive_render::egui::{self, Align2, Color32, Rect, Sense, Stroke, StrokeKind, Vec2, vec2};
use hive_world::ChunkPos;

use super::biome_map::BiomeMap;
use super::chunks::ChunkCache;
use super::panel::{MARGIN, MapPlace};
use crate::streaming::{ChunkStatus, Slice};

/// A chunk's square, in points.
const SQUARE: f32 = 4.0;

/// From one square to the next, in points: a gap of one point keeps two
/// chunks of a color apart. At the sandbox's largest view distance, 16, a view
/// is then 184 points wide, and the two fit in a window of 720 points.
const PITCH: f32 = SQUARE + 1.0;

/// The radius of the dot on a chunk that holds edits, in points: it leaves the
/// square's color around it.
const DOT_RADIUS: f32 = 1.0;

/// Not loaded and no job for it.
const WAITING: Color32 = Color32::from_rgb(96, 96, 96);
/// Not loaded, being generated.
const GENERATING: Color32 = Color32::from_rgb(232, 120, 24);
/// Loaded, with a chunk that has no mesh yet.
const NOT_MESHED: Color32 = Color32::from_rgb(232, 216, 48);
/// Loaded, with a mesh to draw, in view or not.
const DRAWN: Color32 = Color32::from_rgb(48, 176, 72);
/// Loaded, with no face to show: air, or buried.
const NOTHING: Color32 = Color32::from_rgb(56, 104, 184);
/// The dot of a chunk with edits, and the outline of the centre's.
const MARK: Color32 = Color32::WHITE;

/// How far a chunk has got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Waiting,
    Generating,
    NotMeshed,
    Drawn,
    Nothing,
}

impl State {
    /// In the order of the legend: that in which a chunk goes through them,
    /// the two ways of ending last.
    const ALL: [Self; 5] = [
        Self::Waiting,
        Self::Generating,
        Self::NotMeshed,
        Self::Drawn,
        Self::Nothing,
    ];

    fn color(self) -> Color32 {
        match self {
            Self::Waiting => WAITING,
            Self::Generating => GENERATING,
            Self::NotMeshed => NOT_MESHED,
            Self::Drawn => DRAWN,
            Self::Nothing => NOTHING,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Generating => "generating",
            Self::NotMeshed => "loaded, not meshed",
            Self::Drawn => "drawn",
            Self::Nothing => "nothing to draw",
        }
    }
}

/// One chunk of a view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cell {
    /// In chunks from the centre's chunk, as
    /// [`ChunkStatus::offset`](ChunkStatus): x then z from above, x then y
    /// from the side.
    offset: [i32; 2],
    state: State,
    edited: bool,
}

/// What the map shows: the chunks within `radius + 2` of the centre of a
/// streamed world on the two planes through it.
#[derive(Clone, Debug)]
pub(super) struct ChunkMap {
    /// The largest offset on either axis: `radius + 2`.
    reach: u32,
    /// The centre's height, in x and z.
    above: Vec<Cell>,
    /// The centre's z, in x and y.
    side: Vec<Cell>,
}

impl ChunkMap {
    /// A map that reaches `reach` chunks, with none in it: the window has its
    /// size, for the tests of where it stands.
    #[cfg(test)]
    pub(super) fn empty(reach: u32) -> Self {
        Self {
            reach,
            above: Vec::new(),
            side: Vec::new(),
        }
    }

    /// The map of `world` as `cache` draws it, or `None` if the world does not
    /// stream.
    ///
    /// A loaded chunk is drawn when the cache has geometry for it, even one
    /// that is out of date: a stale chunk, or one of the outer shell that was
    /// meshed when it was nearer, is on the screen. It has nothing to draw when
    /// the world does not hold it, which is air, or when that geometry is
    /// empty. Only the chunks shown are looked up.
    pub(super) fn new(world: &crate::WorldState, cache: &ChunkCache) -> Option<Self> {
        let cells = |statuses: Vec<ChunkStatus>| {
            statuses
                .into_iter()
                .map(|status| Cell {
                    offset: status.offset,
                    state: match (status.loaded, status.generating) {
                        (true, _) => loaded_state(world, cache, status.chunk),
                        (false, true) => State::Generating,
                        (false, false) => State::Waiting,
                    },
                    edited: status.edited,
                })
                .collect()
        };
        let (reach, above) = world.slice_statuses(Slice::Above)?;
        let (_, side) = world.slice_statuses(Slice::Side)?;
        Some(Self {
            reach,
            above: cells(above),
            side: cells(side),
        })
    }
}

/// The state of the chunk at `pos`, which is loaded.
fn loaded_state(world: &crate::WorldState, cache: &ChunkCache, pos: ChunkPos) -> State {
    if world.inner().chunk(pos).is_none() {
        return State::Nothing;
    }
    match cache.has_something_to_draw(pos) {
        None => State::NotMeshed,
        Some(true) => State::Drawn,
        Some(false) => State::Nothing,
    }
}

/// Draws the map and its legend into `ctx`, at the top of the screen and
/// `place.right` from its right edge, folded by its title and at first as
/// `place.open` says; the centre's chunk outlined in both views: from above,
/// north (−Z) up and east (+X) to the right, and under it from the south, up
/// (+Y) up and east to the right.
///
/// In a world of biomes the map of the biomes is under it, behind a header of
/// its own, which starts as `place.open` says while the chunks' starts
/// folded, so that the two do not push each other off the screen; the window
/// then scrolls when taller than the screen.
///
/// The title is a header inside the window, not egui's title bar: in egui
/// 0.38.1 the title bar of a folded `auto_sized` window takes no width
/// (`title_ui`), so the window anchored at the right is as narrow as its
/// margins and the title is drawn past it, under what stands there.
pub(super) fn show(ctx: &egui::Context, map: &ChunkMap, place: MapPlace, biomes: &mut BiomeMap) {
    egui::Window::new("Chunks")
        .anchor(Align2::RIGHT_TOP, [-place.right, MARGIN])
        .title_bar(false)
        // As wide as the title, the views and the legend, not egui's default
        // width.
        .auto_sized()
        .show(ctx, |ui| {
            if !biomes.has_source() {
                header(ui, "Chunks", place.open, |ui| views(ui, map));
                return;
            }
            // What the screen has under the window's top, less its frame.
            let frame = ui.style().spacing.window_margin;
            let edges = f32::from(frame.top) + f32::from(frame.bottom);
            let height = (ui.ctx().content_rect().height() - 2.0 * MARGIN - edges).max(0.0);
            egui::ScrollArea::vertical()
                .max_height(height)
                // Or the area would not grow past the window's height so far.
                .min_scrolled_height(height)
                .show(ui, |ui| {
                    header(ui, "Chunks", false, |ui| views(ui, map));
                    header(ui, "Biomes", place.open, |ui| biomes.show(ui));
                });
        });
}

/// A header titled `title`, at first unfolded if `open`, with `contents` under
/// it while it is.
fn header(ui: &mut egui::Ui, title: &str, open: bool, contents: impl FnOnce(&mut egui::Ui)) {
    egui::CollapsingHeader::new(egui::RichText::new(title).heading())
        .default_open(open)
        .show_unindented(ui, contents);
}

/// The two views, one over the other, and the legend.
fn views(ui: &mut egui::Ui, map: &ChunkMap) {
    // A row of the side view grows upwards, one of the view from above towards
    // the south.
    grid(ui, map.reach, &map.above, 1.0);
    // The two discs would otherwise touch at their poles.
    ui.add_space(PITCH);
    grid(ui, map.reach, &map.side, -1.0);
    for state in State::ALL {
        legend(ui, state.name(), |painter, square| {
            painter.rect_filled(square, 0.0, state.color());
        });
    }
    legend(ui, "edited", |painter, square| {
        painter.rect_filled(square, 0.0, DRAWN);
        painter.circle_filled(square.center(), DOT_RADIUS, MARK);
    });
}

/// The squares of one view, `down` being the screen's direction of its second
/// axis: 1 if it grows downwards, -1 upwards.
fn grid(ui: &mut egui::Ui, reach: u32, cells: &[Cell], down: f32) {
    let reach = reach as f32;
    let side = (2.0 * reach + 1.0) * PITCH - (PITCH - SQUARE);
    let (area, _) = ui.allocate_exact_size(Vec2::splat(side), Sense::hover());
    let painter = ui.painter();
    for cell in cells {
        let [a, b] = cell.offset.map(|offset| offset as f32);
        let corner = area.min + vec2(a + reach, down * b + reach) * PITCH;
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
pub(super) fn legend(ui: &mut egui::Ui, name: &str, paint: impl FnOnce(&egui::Painter, Rect)) {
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
    use hive_world::{BlockProperties, RegistryBuilder};

    use super::*;
    use crate::client::drawing::ChunkSettings;
    use crate::convert::api_block;
    use crate::{BlockId, Land, StreamArea, TerrainDef, WorldGenDef, WorldPos};

    /// The view distance of the tests: the map reaches 4 chunks.
    const RADIUS: u32 = 2;

    /// A streamed world of flat ground that ends inside the chunks of height 0,
    /// and its cache, on two inline pools, so that a test decides when a chunk
    /// is generated and when it is meshed.
    struct Fixture {
        world_jobs: Jobs,
        mesh_jobs: Jobs,
        world: crate::WorldState,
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
                world: crate::WorldState::new(registry, &world_jobs),
                world_jobs,
                mesh_jobs,
                cache,
                rock: api_block(rock),
            }
        }

        /// A tick that asks for the area around the chunk `(x, 0, 0)`.
        fn tick(&mut self, x: i32) {
            self.tick_seeded(x, 1);
        }

        /// [`tick`](Self::tick) with the terrain of `seed`: another one leaves
        /// what is loaded stale.
        fn tick_seeded(&mut self, x: i32, seed: u64) {
            let rock = self.rock;
            // Flat ground at half the height of the centre's chunk: below it is
            // rock, with no face to show, and above it air.
            let def = WorldGenDef {
                seed,
                land: Land::Hills(TerrainDef {
                    base_height: 16.0,
                    amplitude: 0.0,
                    wavelength: 64.0,
                    octaves: 1,
                    roughness: 0.5,
                    soil_depth: 1,
                    surface: rock,
                    soil: rock,
                    rock,
                }),
                stages: Vec::new(),
            };
            let area = StreamArea {
                center: WorldPos::new(i64::from(x) * 32 + 1, 0, 1),
                radius: RADIUS,
            };
            self.world.receive_chunks();
            self.world.stream(&def, &area).expect("valid");
            self.world.update_stream();
        }

        /// Loads and meshes everything around the chunk `(x, 0, 0)`.
        fn load(&mut self, x: i32) {
            self.tick(x);
            self.world.finish_loading();
            self.cache
                .finish(&self.world, ChunkSettings::default(), &mut Metrics::new());
        }

        fn map(&self) -> ChunkMap {
            ChunkMap::new(&self.world, &self.cache).expect("streaming")
        }
    }

    fn cell(cells: &[Cell], a: i32, b: i32) -> Cell {
        *cells
            .iter()
            .find(|cell| cell.offset == [a, b])
            .unwrap_or_else(|| panic!("no chunk ({a}, {b})"))
    }

    fn squared(cell: &Cell) -> i32 {
        cell.offset.iter().map(|o| o * o).sum()
    }

    #[test]
    fn there_is_no_map_without_a_stream() {
        let mut f = Fixture::new();
        assert!(ChunkMap::new(&f.world, &f.cache).is_none());
        f.world
            .set_block(WorldPos::new(1, 1, 1), f.rock)
            .expect("loaded everywhere");
        assert!(ChunkMap::new(&f.world, &f.cache).is_none());
    }

    #[test]
    fn a_chunk_is_generating_while_it_has_a_job_and_waiting_without_one() {
        let mut f = Fixture::new();
        f.tick(0);
        let map = f.map();
        assert_eq!(map.reach, 4);
        // A slice has 49 chunks within 4; jobs for the 29 of them within 3.
        for cells in [&map.above, &map.side] {
            assert_eq!(cells.len(), 49);
            for c in cells {
                let expected = if squared(c) <= 9 {
                    State::Generating
                } else {
                    State::Waiting
                };
                assert_eq!((c.state, c.edited), (expected, false), "{:?}", c.offset);
            }
        }
    }

    #[test]
    fn a_loaded_chunk_is_not_meshed_until_the_cache_has_its_chunks() {
        let mut f = Fixture::new();
        f.tick(0);
        // The nearest job is the centre's.
        assert!(f.world_jobs.run_one());
        f.tick(0);
        let map = f.map();
        for cells in [&map.above, &map.side] {
            assert_eq!(cell(cells, 0, 0).state, State::NotMeshed);
            assert_eq!(cell(cells, 1, 0).state, State::Generating);
        }
        // Above and below the centre's.
        assert_eq!(cell(&map.side, 0, 1).state, State::Generating);
        assert_eq!(cell(&map.side, 0, -1).state, State::Generating);
    }

    #[test]
    fn a_loaded_chunk_is_drawn_or_has_nothing_to_draw() {
        let mut f = Fixture::new();
        f.load(0);
        let map = f.map();
        // Meshed within 2 chunks and their neighbours; the shell loaded around
        // lacks neighbours of its own.
        let surrounded = |c: &Cell| {
            let [a, b] = c.offset;
            (a.abs().max(b.abs()) < 2 && squared(c) <= 9) || squared(c) == 4
        };
        for c in &map.above {
            let expected = if surrounded(c) {
                State::Drawn
            } else if squared(c) <= 9 {
                State::NotMeshed
            } else {
                State::Waiting
            };
            assert_eq!(c.state, expected, "above {:?}", c.offset);
        }
        // From the side the ground's profile shows: air above it, which the
        // world does not hold, and rock below, whose meshes are empty.
        for c in &map.side {
            let height = c.offset[1];
            let expected = if squared(c) > 9 {
                State::Waiting
            } else if height > 0 {
                State::Nothing
            } else if !surrounded(c) {
                State::NotMeshed
            } else if height == 0 {
                State::Drawn
            } else {
                State::Nothing
            };
            assert_eq!(c.state, expected, "side {:?}", c.offset);
        }
    }

    #[test]
    fn a_drawn_chunk_stays_drawn_while_its_new_mesh_is_made() {
        let mut f = Fixture::new();
        f.load(0);
        f.world
            .set_block(WorldPos::new(5, 16, 5), BlockId::AIR)
            .expect("loaded");
        f.cache
            .update(&f.world, ChunkSettings::default(), &mut Metrics::new());
        assert_eq!(cell(&f.map().above, 0, 0).state, State::Drawn);
        // And once the new meshes are taken.
        f.mesh_jobs.run_pending(Duration::MAX);
        f.cache
            .update(&f.world, ChunkSettings::default(), &mut Metrics::new());
        assert_eq!(cell(&f.map().above, 0, 0).state, State::Drawn);
    }

    #[test]
    fn a_chunk_being_regenerated_keeps_the_color_of_what_is_loaded() {
        let mut f = Fixture::new();
        f.load(0);
        // Its job is not run: the old chunks stay loaded and drawn.
        f.tick_seeded(0, 2);
        let (_, statuses) = f.world.slice_statuses(Slice::Above).expect("streaming");
        let centre = statuses
            .iter()
            .find(|status| status.offset == [0, 0])
            .expect("the centre");
        assert!(centre.loaded && centre.generating);
        assert_eq!(cell(&f.map().above, 0, 0).state, State::Drawn);
    }

    #[test]
    fn a_chunk_with_edits_has_a_dot_loaded_or_saved() {
        let mut f = Fixture::new();
        f.load(0);
        let edited = |cells: &[Cell]| -> Vec<[i32; 2]> {
            cells
                .iter()
                .filter(|c| c.edited)
                .map(|c| c.offset)
                .collect()
        };
        assert!(edited(&f.map().above).is_empty() && edited(&f.map().side).is_empty());
        // The centre's chunk, on both slices, and the one below it.
        for y in [5, -5] {
            f.world
                .set_block(WorldPos::new(5, y, 5), BlockId::AIR)
                .expect("loaded");
        }
        let map = f.map();
        assert_eq!(edited(&map.above), [[0, 0]]);
        assert_eq!(edited(&map.side), [[0, -1], [0, 0]]);

        // Left far behind, then back to the edge of the map, where the chunks
        // are not asked for: their edits are saved.
        f.load(20);
        assert!(edited(&f.map().above).is_empty() && edited(&f.map().side).is_empty());
        f.tick(4);
        let map = f.map();
        for cells in [&map.above, &map.side] {
            let kept = cell(cells, -4, 0);
            assert_eq!((kept.state, kept.edited), (State::Waiting, true));
        }
    }

    /// What the map drew: its filled rectangles (the window's frame among
    /// them), its outlines and its dots, in painting order.
    #[derive(Default)]
    struct Drawn {
        squares: Vec<(Color32, Rect)>,
        outlines: Vec<Rect>,
        dots: Vec<Pos2>,
    }

    impl Drawn {
        fn walk(&mut self, shape: &Shape) {
            match shape {
                Shape::Rect(rect) if rect.stroke.color == MARK => self.outlines.push(rect.rect),
                Shape::Rect(rect) => self.squares.push((rect.fill, rect.rect)),
                Shape::Circle(circle) if circle.fill == MARK => self.dots.push(circle.center),
                Shape::Vec(shapes) => shapes.iter().for_each(|shape| self.walk(shape)),
                _ => {}
            }
        }

        /// The squares of `color`: those of the views, then the legend's.
        fn squares(&self, color: Color32) -> Vec<Rect> {
            self.squares
                .iter()
                .filter(|&&(fill, _)| fill == color)
                .map(|&(_, rect)| rect)
                .collect()
        }
    }

    fn draw(map: &ChunkMap) -> Drawn {
        let ctx = egui::Context::default();
        // A window fading in would tint the shapes.
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        // egui only lays a new window out in its first frame.
        let [_, output] = [(); 2].map(|()| {
            let place = MapPlace {
                right: 8.0,
                open: true,
            };
            let mut output = ctx.run_ui(RawInput::default(), |ui| {
                show(ui.ctx(), map, place, &mut BiomeMap::default());
            });
            output.textures_delta.clear();
            output
        });
        let mut drawn = Drawn::default();
        for clipped in &output.shapes {
            drawn.walk(&clipped.shape);
        }
        drawn
    }

    #[test]
    fn north_and_up_are_up_and_each_state_has_its_color_in_both_views() {
        // The centre, then one square along each way of the second axis and
        // along the first: the same in both views.
        let offsets = [[0, 0], [0, -1], [0, 1], [1, 0], [-1, 0]];
        let cells = |edited: [i32; 2]| -> Vec<Cell> {
            offsets
                .into_iter()
                .zip(State::ALL)
                .map(|(offset, state)| Cell {
                    offset,
                    state,
                    edited: offset == edited,
                })
                .collect()
        };
        let map = ChunkMap {
            reach: 1,
            above: cells([0, 1]),
            side: cells([0, -1]),
        };
        let drawn = draw(&map);
        // The first two squares of a color are the views', from above first.
        let views = State::ALL.map(|state| drawn.squares(state.color()));
        let [above, side] = [0, 1].map(|view| views.each_ref().map(|squares| squares[view]));
        for view in [above, side] {
            for square in view {
                assert_eq!(square.size(), Vec2::splat(SQUARE));
            }
        }
        // By `State::ALL`: offsets (0, 0), (0, -1), (0, 1), (1, 0), (-1, 0).
        let steps = |view: [Rect; 5]| view.map(|square| (square.min - view[0].min) / PITCH);
        let expected = |down: f32| offsets.map(|[a, b]| vec2(a as f32, down * b as f32));
        assert_eq!(steps(above), expected(1.0), "north is up");
        assert_eq!(steps(side), expected(-1.0), "up is up");
        // The side view is under the other, clear of it.
        assert!((above[0].min.x - side[0].min.x).abs() < 0.01);
        assert!(side[2].min.y > above[2].max.y);
        // An outline around each centre.
        assert_eq!(drawn.outlines, [above[0], side[0]]);
        // A dot on each edited chunk, and the legend's: from above the square
        // south of the centre, from the side the one below it.
        assert_eq!(drawn.dots.len(), 3);
        assert_eq!(drawn.dots[0], above[2].center());
        assert_eq!(drawn.dots[1], side[1].center());
    }

    #[test]
    fn the_window_is_as_wide_as_its_views() {
        // The sandbox's view distance, 12.
        let reach = 14;
        let map = ChunkMap {
            reach,
            above: Vec::new(),
            side: Vec::new(),
        };
        let view = (2 * reach + 1) as f32 * PITCH;
        // The window's frame is its widest rectangle.
        let width = draw(&map)
            .squares
            .iter()
            .map(|(_, rect)| rect.width())
            .fold(0.0, f32::max);
        // The views and the window's margins.
        assert!((view..view + 20.0).contains(&width), "{width}");
    }
}
