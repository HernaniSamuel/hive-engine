use std::borrow::Cow;
use std::time::Duration;

use hive_diagnostics::{Instant, Metrics};
use hive_render::egui::{ImageData, RawInput};
use hive_world::{BlockProperties, RegistryBuilder};

use super::*;
use crate::client::chunks::ChunkCache;
use crate::client::debug::{DebugPanel, Failed, Shown};
use crate::client::readings::Readings;
use crate::client::tuning::Tuning;
use crate::{
    BiomeDef, BiomeLayout, BlockDef, BlockId, Climate, Color, Frame, Game, PresentInput, Runner,
    Setup, SetupError, StreamArea, TerrainDef, TickInput, TickRate, World, WorldGenDef, WorldPos,
};

/// The view distance of the tests.
const RADIUS: u32 = 2;

/// Flat ground of one block, so that no slope shades a biome's color.
fn flat(block: BlockId) -> TerrainDef {
    TerrainDef {
        base_height: 8.0,
        amplitude: 0.0,
        wavelength: 64.0,
        octaves: 1,
        roughness: 0.5,
        soil_depth: 1,
        surface: block,
        soil: block,
        rock: block,
    }
}

fn biome(name: &str, temperature: f32, red: f32, block: BlockId) -> BiomeDef {
    BiomeDef {
        name: name.to_owned(),
        color: Color {
            r: red,
            g: 1.0 - red,
            b: 0.0,
        },
        climate: Climate {
            temperature,
            humidity: 0.5,
        },
        land: flat(block),
        high: None,
    }
}

/// Two biomes, cold and warm.
fn biomes(block: BlockId) -> Vec<BiomeDef> {
    vec![
        biome("test:cold", 0.3, 0.0, block),
        biome("test:warm", 0.7, 1.0, block),
    ]
}

fn def(seed: u64) -> WorldGenDef {
    WorldGenDef {
        seed,
        land: crate::Land::Biomes(BiomeLayout {
            size: 1024.0,
            blend: 0.1,
            trees: 1.0,
            sea: None,
        }),
    }
}

/// A world of the two biomes on an inline pool, whose jobs are the map's
/// alone: the stream is asked for and never updated.
struct Fixture {
    jobs: Jobs,
    world: crate::WorldState,
    registry: hive_world::BlockRegistry,
    ctx: egui::Context,
    map: BiomeMap,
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
        let jobs = Jobs::inline();
        let world = crate::WorldState::new(registry.clone(), &jobs)
            .with_biomes(&biomes(crate::convert::api_block(rock)), &[]);
        let mut fixture = Self {
            jobs,
            world,
            registry,
            ctx: egui::Context::default(),
            map: BiomeMap::default(),
        };
        fixture.stream(1, (0, 0), RADIUS);
        fixture
    }

    /// Asks for the biomes of `seed` around the chunk `(x, 0, z)`.
    fn stream(&mut self, seed: u64, (x, z): (i64, i64), radius: u32) {
        let area = StreamArea {
            center: WorldPos::new(x * 32 + 1, 0, z * 32 + 1),
            radius,
        };
        self.world.stream(&def(seed), &area).expect("valid");
    }

    /// A run of the panel: the source, then the map; the images it uploaded.
    fn run(&mut self) -> Vec<Vec<Color32>> {
        self.map.set_source(Source::of(&self.world), &self.jobs);
        let map = &mut self.map;
        let mut output = self.ctx.run_ui(RawInput::default(), |ui| map.show(ui));
        let uploaded = output
            .textures_delta
            .set
            .values()
            .flatten()
            .filter_map(|delta| match &delta.image {
                ImageData::Color(image) => {
                    (image.resolution() == [SIDE, SIDE]).then(|| image.pixels().to_vec())
                }
            })
            .collect();
        output.textures_delta.clear();
        uploaded
    }

    /// Runs every queued job, returning how many.
    fn run_jobs(&self) -> usize {
        std::iter::from_fn(|| self.jobs.run_one().then_some(())).count()
    }

    /// Runs until the picture asked for is on the screen, and gives it.
    fn picture(&mut self) -> Vec<Color32> {
        self.run();
        self.run_jobs();
        self.run().pop().expect("a whole picture")
    }

    /// What `picture` of the world of `seed` around the block `center`, a
    /// sample every `step` blocks, must be: the color of each sample's biome.
    fn expected(&self, seed: u64, [x, z]: [i64; 2], step: i64) -> Vec<Color32> {
        let land =
            crate::convert::engine_world_gen(&self.registry, self.world.biomes(), &def(seed))
                .expect("biomes declared");
        let generator = Generator::new(&land);
        let colors = Source::of(&self.world).expect("biomes").colors;
        let half = 64 * step;
        (0..SIDE as i64)
            .flat_map(|j| (0..SIDE as i64).map(move |i| (i, j)))
            .map(|(i, j)| {
                let ground = generator
                    .ground(x - half + i * step, z - half + j * step)
                    .expect("a land");
                colors[ground.biome.expect("a biome")]
            })
            .collect()
    }
}

#[test]
fn a_sample_has_the_color_of_its_biome_with_north_up_and_east_right() {
    let mut f = Fixture::new();
    let picture = f.picture();
    // The centre of chunk (0, 0) is the block (16, 16).
    assert!(picture == f.expected(1, [16, 16], 32));
    let colors = Source::of(&f.world).expect("biomes").colors;
    for color in colors {
        assert!(picture.contains(&color), "both biomes are in 4 km");
    }
}

#[test]
fn it_is_made_again_only_for_a_new_definition_color_scale_or_a_far_camera() {
    let mut f = Fixture::new();
    f.run();
    assert_eq!(f.map.requests, 1);
    // Still being made.
    f.run();
    assert_eq!(f.map.requests, 1);
    f.run_jobs();
    f.run();
    assert!(f.map.pending.is_none());

    // 7 chunks are 224 blocks, under 8 samples of 32; the view distance only
    // moves the circle.
    f.stream(1, (7, -7), RADIUS);
    f.run();
    f.stream(1, (0, 0), RADIUS + 3);
    f.run();
    assert_eq!(f.map.requests, 1);

    for (requests, chunk) in [(2, (8, 0)), (3, (8, -8))] {
        f.stream(1, chunk, RADIUS);
        f.run();
        assert_eq!(f.map.requests, requests, "{chunk:?}");
    }
    f.stream(2, (8, -8), RADIUS);
    f.run();
    assert_eq!(f.map.requests, 4, "another definition");
    f.map.step = 8;
    f.run();
    assert_eq!(f.map.requests, 5, "another scale");
    let mut source = Source::of(&f.world).expect("biomes");
    source.colors[0] = Color32::WHITE;
    f.map.set_source(Some(source), &f.jobs);
    let map = &mut f.map;
    let mut output = f.ctx.run_ui(RawInput::default(), |ui| map.show(ui));
    output.textures_delta.clear();
    assert_eq!(f.map.requests, 6, "another color");
}

#[test]
fn a_late_band_of_an_older_request_is_dropped() {
    let mut f = Fixture::new();
    f.run();
    f.stream(2, (0, 0), RADIUS);
    f.run();
    assert_eq!(f.map.requests, 2);
    // The bands of the first request run first.
    for _ in 0..BANDS {
        assert!(f.jobs.run_one());
    }
    assert!(f.run().is_empty(), "nothing of the old request is shown");
    assert_eq!(f.map.pending.as_ref().map(|p| p.left), Some(BANDS));
    assert_eq!(f.run_jobs(), BANDS);
    let picture = f.run().pop().expect("the second picture");
    assert!(picture == f.expected(2, [16, 16], 32));
}

#[test]
fn a_reload_that_only_recolors_a_biome_recolors_the_map() {
    let mut f = Fixture::new();
    let before = f.picture();
    let block = crate::convert::api_block(f.registry.id("test:rock").expect("registered"));
    let mut declared = biomes(block);
    declared[0].color = Color {
        r: 0.0,
        g: 0.0,
        b: 1.0,
    };
    f.world.reload(f.registry.clone(), 0, &declared, &[]);
    let after = f.picture();
    assert_eq!(f.map.requests, 2);
    let blue = Color32::from_rgb(0, 0, 255);
    assert!(!before.contains(&blue));
    assert!(after.contains(&blue));
}

#[test]
fn the_picture_moves_against_the_camera() {
    // The camera 64 blocks east and 32 north of the picture's middle: the
    // picture is 2 samples west and 1 south of the screen's.
    assert_eq!(shift([0, 0], [64, -32], 32), vec2(-4.0, 2.0));
    assert_eq!(shift([0, 0], [0, 0], 8), Vec2::ZERO);
}

#[test]
fn a_slope_facing_the_north_west_is_lighter() {
    assert_eq!(shade(70, 70, 70, 32), FLAT);
    assert!(shade(70, 80, 70, 32) > FLAT, "rises to the east");
    assert!(shade(70, 70, 80, 32) > FLAT, "rises to the south");
    assert!(shade(70, 60, 70, 32) < FLAT, "falls to the east");
    assert_eq!(shade(0, 10_000, 10_000, 8), 179, "1.4 at most");
    assert_eq!(shade(10_000, 0, 0, 8), 77, "0.6 at least");
}

#[test]
fn a_bands_bytes_give_the_same_samples() {
    let f = Fixture::new();
    let source = Source::of(&f.world).expect("biomes");
    for origin in [[-5000, 123], [i64::MAX - 100, i64::MIN + 100]] {
        let band = Band {
            def: source.def.clone(),
            generator: Arc::clone(&source.generator),
            origin,
            step: 16,
            first: 112,
        };
        let mut bytes = Vec::new();
        band.encode(&mut bytes);
        let decoded = Band::decode(&bytes);
        assert_eq!(decoded.def, band.def);
        assert_eq!(
            (decoded.origin, decoded.step, decoded.first),
            (origin, 16, 112)
        );
        let samples = band.run();
        assert_eq!(samples.len(), ROWS * SIDE);
        assert_eq!(decoded.run(), samples);
        let mut out = Vec::new();
        Band::encode_output(&samples, &mut out);
        assert_eq!(Band::decode_output(&out), samples);
    }
}

/// Streams biomes, or hills, around the origin.
struct Streaming {
    hills: bool,
}

impl Game for Streaming {
    fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
        setup.block(&BlockDef::new("test:rock"))?;
        for biome in biomes(BlockId::new(1)) {
            setup.biome(biome)?;
        }
        Ok(())
    }

    fn tick(&mut self, _: &TickInput, world: &mut World) {
        let mut def = def(1);
        if self.hills {
            def.land = crate::Land::Hills(flat(BlockId::new(1)));
        }
        let area = StreamArea {
            center: WorldPos::new(0, 0, 0),
            radius: RADIUS,
        };
        world.stream(&def, &area).expect("valid");
    }

    fn present(&self, _: &PresentInput, _: &mut Frame) {}
}

/// The id egui 0.38 gives the window titled `title`: it hashes the title's
/// atoms' text, which is an `Option`.
fn window_id(title: &str) -> egui::Id {
    egui::Id::unique(Some(Cow::Borrowed(title)))
}

/// The jobs left by `runs` runs of the panel over a world of `hills` or of
/// biomes, loaded, on a screen of `screen` points, and where the map's window
/// then stands.
fn run_panel_over(hills: bool, screen: Vec2, runs: usize) -> (usize, Rect) {
    let mut runner = Runner::with_jobs(Streaming { hills }, TickRate::DEFAULT, Jobs::inline())
        .expect("the game starts");
    runner.step();
    runner.finish_loading();
    while runner.jobs().run_one() {}
    let mut panel = DebugPanel::new(TickRate::DEFAULT);
    let cache = ChunkCache::new(runner.world().inner().registry(), runner.jobs());
    for _ in 0..runs {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, screen)),
            ..RawInput::default()
        };
        let _ = panel.run(
            Instant::now() + Duration::from_secs(1),
            input,
            &mut runner,
            &mut Metrics::new(),
            &mut [],
            Shown {
                tuning: &Tuning::default(),
                readings: &Readings::empty(),
                failed: Failed::default(),
                chunks: &cache,
                game: None,
                save: None,
            },
        );
        panel.painted();
    }
    let window = panel
        .context()
        .memory(|memory| memory.area_rect(window_id("Chunks")))
        .expect("the window of the maps");
    let jobs = std::iter::from_fn(|| runner.jobs().run_one().then_some(())).count();
    (jobs, window)
}

#[test]
fn only_an_unfolded_map_of_a_world_of_biomes_makes_jobs() {
    let jobs = |hills, width| run_panel_over(hills, vec2(width, 720.0), 2).0;
    assert_eq!(jobs(false, 1280.0), BANDS);
    // Under 1200 points it starts folded.
    assert_eq!(jobs(false, 1100.0), 0, "folded");
    assert_eq!(jobs(true, 1280.0), 0, "hills");
}

#[test]
fn the_window_of_the_maps_is_no_taller_than_the_screen() {
    let height = |screen| run_panel_over(false, vec2(1280.0, screen), 4).1.height();
    let whole = height(720.0);
    assert!(whole > EXTENT, "the map is in it: {whole}");
    assert!(height(250.0) <= 250.0, "it scrolls");
}
