//! The sandbox's generated worlds, `terrain` (hills) and `biomes`: the area
//! each asks the engine to stream around the camera, the sliders that shape it
//! and say how far it reaches, and where its camera starts. The engine does the
//! generating (ADR 0025); the game only says what and where, on every tick. The
//! biomes themselves are declared by `biomes.rs`; their sea (ADR 0054), whose
//! blocks are water and sand, is part of what is asked for here, and so are the
//! game's own stages: the islands over them (`islands.rs`) and the villages and
//! roads on them (`villages.rs`), whose code is one value, as the engine has it.

use hive_api::math::Vec3;
use hive_api::{
    BiomeLayout, Land, MapRegion, ParamId, Place, SeaDef, Setup, SetupError, ShapeColumn,
    StageChunk, StageId, StageUse, StageWorld, Stages, StreamArea, TerrainDef, TickInput, World,
    WorldGenDef, WorldPos,
};

use super::islands::{self, Islands};
use super::villages::{self, Villages};
use super::{Blocks, Start};

/// The height the noise swings around, in blocks: with the default 56 blocks of
/// amplitude the ground is between y = 8 and 120.
pub(super) const BASE_HEIGHT: f32 = 64.0;

/// Blocks of dirt under the grass.
const SOIL_DEPTH: u8 = 3;

/// Ranges and defaults of `sandbox:seed`, `sandbox:amplitude` (blocks),
/// `sandbox:wavelength` (blocks, of the first octave), `sandbox:octaves` and
/// `sandbox:roughness`, set by the M6 plan; the M8b plan raised the largest
/// amplitude and wavelength, for mountains, and kept the defaults. Seed and
/// octaves are integers behind a slider of `f32`, rounded by `def`.
const SEED: (f32, f32, f32) = (0.0, 999.0, 7.0);
const AMPLITUDE: (f32, f32, f32) = (0.0, 512.0, 56.0);
const WAVELENGTH: (f32, f32, f32) = (32.0, 2048.0, 160.0);
const OCTAVES: (f32, f32, f32) = (1.0, 8.0, 5.0);
const ROUGHNESS: (f32, f32, f32) = (0.0, 1.0, 0.5);

/// Ranges and defaults of `sandbox:biome_size`, the width in blocks of the
/// largest zones of climate, and `sandbox:biome_blend`, how far in climate
/// another biome still shapes the ground (the M20 plan's values).
const BIOME_SIZE: (f32, f32, f32) = (256.0, 8192.0, 1024.0);
const BIOME_BLEND: (f32, f32, f32) = (0.01, 0.5, 0.12);
/// Range and default of `sandbox:trees`, the factor over every tree's density
/// (the M21 plan's values): 0 grows none, 2 twice as many.
const TREES: (f32, f32, f32) = (0.0, 2.0, 1.0);

/// Ranges and defaults of `sandbox:sea`, about how much of the world of biomes
/// is sea (0 is none, the world of M21), `sandbox:sea_level`, the height of the
/// top of the water, and `sandbox:sea_size`, how large seas and continents are
/// (the M22a plan's values). A level of 62 is below most of the ground of the
/// flat biomes, so that a lake away from the sea is rare.
const SEA: (f32, f32, f32) = (0.0, 0.95, 0.4);
const SEA_LEVEL: (f32, f32, f32) = (0.0, 128.0, 62.0);
const SEA_SIZE: (f32, f32, f32) = (512.0, 8192.0, 3000.0);

/// What the sea has no slider for (the M22a plan's values): the blocks from the
/// shore to land at its full height, the depth of the open sea, and the blocks
/// above the level that are beach.
const SEA_COAST: f32 = 160.0;
const SEA_DEPTH: f32 = 30.0;
const BEACH_HEIGHT: u8 = 2;

/// Range and default of `sandbox:islands`, how large and how many the floating
/// islands are (the M23a plan's values): 0 is none, the world of M22a.
const ISLANDS: (f32, f32, f32) = (0.0, 1.0, 1.0);

/// Range and default of `sandbox:villages`, the chance that a cell that could
/// have a village has one (the M23b plan's values): 0 is none, the world of
/// M23a.
const VILLAGES: (f32, f32, f32) = (0.0, 1.0, 1.0);

/// Range and default of `sandbox:view_distance`, in chunks, set by the M7 plan:
/// 12 chunks are 384 m. An integer behind a slider of `f32`, rounded.
const VIEW_DISTANCE: (f32, f32, f32) = (4.0, 16.0, 12.0);

/// Where the camera starts: above every height of the default sliders (120),
/// south of the origin, looking down at it. It flies 25 m/s, which crosses a
/// chunk in a little over a second.
pub(super) const START: Start = Start {
    position: Vec3::new(0.0, 140.0, 200.0),
    target: Vec3::new(0.0, 60.0, 0.0),
    speed: 25.0,
};

/// Where the camera of the world `biomes` starts, but in the window, which
/// lands the player at [`BIOMES_LANDING`]: above the highest ground,
/// 280 (the mountains' 150 + 130), over the plains by a coast and looking north:
/// the sea to the north-west, a beach under it, the desert beyond and, to the
/// west, pines on a mountain that comes down to the water. With the
/// default seed and sea (chosen by looking at pictures). It flies as fast as in
/// `terrain`.
pub(super) const BIOMES_START: Start = Start {
    position: Vec3::new(600.0, 300.0, 500.0),
    target: Vec3::new(549.0, 66.0, 162.0),
    speed: 25.0,
};

/// Where the window puts a new player of the world `biomes`: on the ground
/// under `position`, on grass behind a beach, looking level towards `target`,
/// a point of the sea to the north-west some 80 blocks of land away, with a
/// mountain that comes down to the water on the left. Until the ground there
/// has loaded the camera waits at `position`, as high as
/// [`BIOMES_START`], looking down at `target`. With the default seed and sea
/// (chosen by looking at pictures from eye height).
pub(super) const BIOMES_LANDING: Start = Start {
    position: Vec3::new(580.5, 300.0, 340.5),
    target: Vec3::new(455.0, 63.0, 241.0),
    speed: 25.0,
};

/// The view of the scene `coast`, from 22 blocks above the sea and over the
/// land behind a beach: the sea to the left, the desert ahead and the plains to
/// the right, with the default seed and sea (chosen by looking at pictures).
pub(super) const COAST: Start = Start {
    position: Vec3::new(545.0, 84.0, 390.0),
    target: Vec3::new(560.0, 62.0, 331.6),
    speed: 25.0,
};

/// The view of the scene `islands`, a little below the tops of two islands, one
/// of grass and one of stone, with the sea and three biomes under them, with
/// the default sliders (chosen by looking at pictures).
pub(super) const AMONG_ISLANDS: Start = Start {
    position: Vec3::new(760.0, 232.0, 420.0),
    target: Vec3::new(608.0, 183.0, 300.0),
    speed: 25.0,
};

/// The view of the scene `village`, from the road that leaves the village
/// nearest to the landing to the south, 24 blocks above its clearing, over the
/// huts: the sea and the desert behind them and the road to the east on the
/// right, with the default sliders (chosen by looking at pictures).
pub(super) const VILLAGE: Start = Start {
    position: Vec3::new(712.0, 94.0, 410.0),
    target: Vec3::new(712.0, 66.0, 369.0),
    speed: 25.0,
};

/// The view of the scene `mountains`, set by the M8b plan: with its sliders
/// ([`TerrainWorld::mountains`]) and the default seed, the ground under the
/// camera is near y = -100 and the heights in view run from about -100 to 130
/// (measured).
pub(super) const MOUNTAINS: Start = Start {
    position: Vec3::new(0.0, 60.0, 128.0),
    target: Vec3::new(-160.0, 40.0, -160.0),
    speed: 25.0,
};

/// The view of the scene `forest`, among the oaks and pines of a forest 300
/// blocks south-east of the start of the biomes, with the default seed and sea:
/// the eyes of a body standing on the ground there, which is at y = 67 (1.62
/// above its feet at 68), looking west and slightly up at the crowns (chosen by
/// looking at pictures).
pub(super) const FOREST: Start = Start {
    position: Vec3::new(840.5, 69.62, 700.5),
    target: Vec3::new(830.5, 70.62, 700.5),
    speed: 25.0,
};

/// A slider of a generated world.
#[derive(Clone, Copy, Debug)]
struct Slider {
    /// Its value as of the last tick that changed it.
    value: f32,
    /// Declared by [`TerrainWorld::declare`]; `None` before it.
    id: Option<ParamId>,
}

impl Slider {
    /// The slider of `range` (its ends and default), not yet declared.
    fn new((_, _, default): (f32, f32, f32)) -> Self {
        Self {
            value: default,
            id: None,
        }
    }

    /// Declares it as `name`, with the value it holds as the default, which the
    /// first tick hands back.
    ///
    /// # Errors
    ///
    /// Those of [`Setup::param`].
    fn declare(
        &mut self,
        setup: &mut Setup,
        name: &str,
        (min, max, _): (f32, f32, f32),
    ) -> Result<(), SetupError> {
        self.id = Some(setup.param(name, min..=max, self.value)?);
        Ok(())
    }

    /// Takes its value, if it changed.
    fn read(&mut self, input: &TickInput) {
        if let Some(changed) = self.id.and_then(|id| input.param(id)) {
            self.value = changed;
        }
    }
}

/// The land a generated world asks for, with the sliders that shape it.
#[derive(Debug)]
enum Shape {
    /// The world `terrain`.
    Hills {
        amplitude: Slider,
        wavelength: Slider,
        octaves: Slider,
        roughness: Slider,
    },
    /// The world `biomes`.
    Biomes {
        size: Slider,
        blend: Slider,
        trees: Slider,
        sea: Slider,
        sea_level: Slider,
        sea_size: Slider,
        islands: Slider,
        villages: Slider,
        /// The game's own stages, declared with the sliders; `None` before it.
        stages: Option<BiomeStages<StageId>>,
    },
}

/// One of each of the stages of the world of biomes.
#[derive(Clone, Copy, Debug)]
struct BiomeStages<I, V = I> {
    islands: I,
    villages: V,
}

/// Their code: what is asked of a stage goes to the one with its id. Only the
/// villages have a map and shape the ground.
impl Stages for BiomeStages<Islands, Villages> {
    fn copy(&self) -> Box<dyn Stages> {
        Box::new(Self {
            islands: self.islands.copy(),
            villages: self.villages.copy(),
        })
    }

    fn start(&mut self, world: &StageWorld) {
        self.islands.start(world);
        self.villages.start(world);
    }

    fn run(&mut self, stage: StageId, chunk: &mut StageChunk<'_>) {
        if stage == self.islands.id {
            self.islands.run(chunk);
        } else if stage == self.villages.id {
            self.villages.run(chunk);
        }
    }

    fn map(&mut self, stage: StageId, region: &MapRegion<'_>) -> Vec<u8> {
        if stage == self.villages.id {
            self.villages.map(region)
        } else {
            Vec::new()
        }
    }

    fn shape(&mut self, stage: StageId, column: &mut ShapeColumn<'_>) {
        if stage == self.villages.id {
            self.villages.shape(column);
        }
    }
}

/// A world the engine generates, and the sliders' values as of the last tick
/// that changed them.
#[derive(Debug)]
pub(super) struct TerrainWorld {
    seed: Slider,
    view_distance: Slider,
    shape: Shape,
    /// Set in the scene `blast` until the first tick has given its orders.
    pub(super) blast: bool,
}

impl TerrainWorld {
    /// The world `terrain`: hills, with the sliders at their defaults, not yet
    /// declared.
    pub(super) fn hills() -> Self {
        Self::of(Shape::Hills {
            amplitude: Slider::new(AMPLITUDE),
            wavelength: Slider::new(WAVELENGTH),
            octaves: Slider::new(OCTAVES),
            roughness: Slider::new(ROUGHNESS),
        })
    }

    /// The world `biomes`, with the sliders at their defaults, not yet
    /// declared.
    pub(super) fn biomes() -> Self {
        Self::of(Shape::Biomes {
            size: Slider::new(BIOME_SIZE),
            blend: Slider::new(BIOME_BLEND),
            trees: Slider::new(TREES),
            sea: Slider::new(SEA),
            sea_level: Slider::new(SEA_LEVEL),
            sea_size: Slider::new(SEA_SIZE),
            islands: Slider::new(ISLANDS),
            villages: Slider::new(VILLAGES),
            stages: None,
        })
    }

    fn of(shape: Shape) -> Self {
        Self {
            seed: Slider::new(SEED),
            view_distance: Slider::new(VIEW_DISTANCE),
            shape,
            blast: false,
        }
    }

    /// Whether this is the world `terrain`, of hills.
    pub(super) fn is_hills(&self) -> bool {
        matches!(self.shape, Shape::Hills { .. })
    }

    /// The sliders of the scene `mountains`, a world of hills with amplitude
    /// 400 and wavelength 1024 (the M8b plan), the others at their defaults.
    pub(super) fn mountains() -> Self {
        let mut world = Self::hills();
        if let Shape::Hills {
            amplitude,
            wavelength,
            ..
        } = &mut world.shape
        {
            amplitude.value = 400.0;
            wavelength.value = 1024.0;
        }
        world
    }

    /// Makes the values given the sliders' defaults, each brought into its
    /// slider's range, before [`declare`](Self::declare) declares them. A world
    /// of biomes has no octaves.
    pub(super) fn start_at(&mut self, octaves: Option<f32>, view_distance: Option<f32>) {
        if let (Some(value), Shape::Hills { octaves, .. }) = (octaves, &mut self.shape) {
            octaves.value = value.clamp(OCTAVES.0, OCTAVES.1);
        }
        if let Some(value) = view_distance {
            self.view_distance.value = value.clamp(VIEW_DISTANCE.0, VIEW_DISTANCE.1);
        }
    }

    /// Declares the world's sliders, `sandbox:seed`, those of its land, and
    /// `sandbox:view_distance`, and the stages of the biomes.
    ///
    /// # Errors
    ///
    /// Those of [`Setup::param`] and [`Setup::stage`].
    pub(super) fn declare(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
        self.seed.declare(setup, "sandbox:seed", SEED)?;
        match &mut self.shape {
            Shape::Hills {
                amplitude,
                wavelength,
                octaves,
                roughness,
            } => {
                amplitude.declare(setup, "sandbox:amplitude", AMPLITUDE)?;
                wavelength.declare(setup, "sandbox:wavelength", WAVELENGTH)?;
                octaves.declare(setup, "sandbox:octaves", OCTAVES)?;
                roughness.declare(setup, "sandbox:roughness", ROUGHNESS)?;
            }
            Shape::Biomes {
                size,
                blend,
                trees,
                sea,
                sea_level,
                sea_size,
                islands,
                villages,
                stages,
            } => {
                size.declare(setup, "sandbox:biome_size", BIOME_SIZE)?;
                blend.declare(setup, "sandbox:biome_blend", BIOME_BLEND)?;
                trees.declare(setup, "sandbox:trees", TREES)?;
                sea.declare(setup, "sandbox:sea", SEA)?;
                sea_level.declare(setup, "sandbox:sea_level", SEA_LEVEL)?;
                sea_size.declare(setup, "sandbox:sea_size", SEA_SIZE)?;
                islands.declare(setup, "sandbox:islands", ISLANDS)?;
                villages.declare(setup, "sandbox:villages", VILLAGES)?;
                *stages = Some(BiomeStages {
                    islands: setup.stage(islands::declaration())?,
                    villages: setup.stage(villages::declaration())?,
                });
            }
        }
        self.view_distance
            .declare(setup, "sandbox:view_distance", VIEW_DISTANCE)
    }

    /// The code of the stages it declared, over `blocks`; `None` for the hills,
    /// which have none.
    pub(super) fn stages(&self, blocks: Blocks) -> Option<Box<dyn Stages>> {
        match self.shape {
            Shape::Hills { .. } => None,
            Shape::Biomes { stages, .. } => {
                let BiomeStages { islands, villages } = stages?;
                Some(Box::new(BiomeStages {
                    islands: Islands::new(islands, blocks),
                    villages: Villages::new(villages, blocks),
                }))
            }
        }
    }

    /// Takes the sliders that changed and asks for the world they describe
    /// around `camera`.
    ///
    /// It asks on every tick: the engine loads what is missing around the
    /// centre, and a changed definition regenerates from there.
    pub(super) fn tick(
        &mut self,
        input: &TickInput,
        blocks: Blocks,
        camera: Vec3,
        world: &mut World,
    ) {
        self.seed.read(input);
        self.view_distance.read(input);
        match &mut self.shape {
            Shape::Hills {
                amplitude,
                wavelength,
                octaves,
                roughness,
            } => {
                for slider in [amplitude, wavelength, octaves, roughness] {
                    slider.read(input);
                }
            }
            Shape::Biomes {
                size,
                blend,
                trees,
                sea,
                sea_level,
                sea_size,
                islands,
                villages,
                stages: _,
            } => {
                for slider in [
                    size, blend, trees, sea, sea_level, sea_size, islands, villages,
                ] {
                    slider.read(input);
                }
            }
        }
        // The blocks, the biomes and the stages are declared and the slider stops
        // at 16, the largest radius the engine takes, so none of the refusals can
        // happen.
        let asked = world.stream(&self.def(blocks), &self.area(camera));
        debug_assert!(asked.is_ok(), "{asked:?}");
    }

    /// The chunks around the block `camera` is in.
    fn area(&self, camera: Vec3) -> StreamArea {
        StreamArea {
            center: WorldPos::from(camera.floor().as_i64vec3()),
            radius: self.view_distance.value.round() as u32,
        }
    }

    /// The definition the sliders describe: hills of grass over dirt over
    /// stone, or the declared biomes.
    pub(super) fn def(&self, blocks: Blocks) -> WorldGenDef {
        let land = match &self.shape {
            Shape::Hills {
                amplitude,
                wavelength,
                octaves,
                roughness,
            } => Land::Hills(TerrainDef {
                base_height: BASE_HEIGHT,
                amplitude: amplitude.value,
                wavelength: wavelength.value,
                octaves: octaves.value.round() as u8,
                roughness: roughness.value,
                soil_depth: SOIL_DEPTH,
                surface: blocks.grass,
                soil: blocks.dirt,
                rock: blocks.stone,
            }),
            Shape::Biomes {
                size,
                blend,
                trees,
                sea,
                sea_level,
                sea_size,
                ..
            } => Land::Biomes(BiomeLayout {
                size: size.value,
                blend: blend.value,
                trees: trees.value,
                // At 0 the definition of a world with no sea, so that the world
                // is the one of before it, with what was built there.
                sea: (sea.value > 0.0).then_some(SeaDef {
                    level: sea_level.value,
                    share: sea.value,
                    size: sea_size.value,
                    coast: SEA_COAST,
                    depth: SEA_DEPTH,
                    beach_height: BEACH_HEIGHT,
                    water: blocks.water,
                    floor: blocks.sand,
                    beach: blocks.sand,
                }),
            }),
        };
        WorldGenDef {
            // The engine keeps a slider within its range, so the casts of the
            // rounded values are exact.
            seed: self.seed.value.round() as u64,
            land,
            stages: self.listed(),
        }
    }

    /// The stages the sliders ask for. One at 0 leaves its stage out, as with the
    /// sea, so that the world is the one from before it, with what was built
    /// there.
    fn listed(&self) -> Vec<StageUse> {
        let Shape::Biomes {
            islands,
            villages,
            stages: Some(stages),
            ..
        } = self.shape
        else {
            return Vec::new();
        };
        [
            // Before the trees, which write over air alone, so that the crown of
            // one beside a clearing does not reach into a hut.
            (stages.villages, Place::BeforeTrees, villages.value),
            // So that a pine on a mountain that reaches an island stays whole.
            (stages.islands, Place::AfterTrees, islands.value),
        ]
        .into_iter()
        .filter(|&(.., amount)| amount > 0.0)
        .map(|(stage, place, amount)| StageUse {
            stage,
            place,
            values: vec![amount],
        })
        .collect()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use hive::math::Vec2;
    use hive::{BlockId, Camera, Runner, TickRate};

    use super::*;
    use crate::player::Body;
    use crate::tests::{camera_of, fly};
    use crate::{Mode, Opening, Sandbox, Scenery, WorldKind};

    fn runner() -> Runner<Sandbox> {
        Runner::new(Sandbox::new(WorldKind::Terrain), TickRate::DEFAULT).unwrap()
    }

    /// The highest block of the column at `(x, z)` below y = 128, if any.
    fn height(r: &Runner<Sandbox>, x: i64, z: i64) -> Option<i64> {
        (0..128)
            .rev()
            .find(|&y| r.world().block(WorldPos::new(x, y, z)) != BlockId::AIR)
    }

    /// The heights on a grid around the camera's start, within the smallest
    /// view distance.
    fn centre_heights(r: &Runner<Sandbox>) -> Vec<Option<i64>> {
        let camera = START.position.floor().as_i64vec3();
        (-64..64)
            .step_by(7)
            .flat_map(|x| (-64..64).step_by(7).map(move |z| (x, z)))
            .map(|(x, z)| height(r, camera.x + x, camera.z + z))
            .collect()
    }

    /// A tick and everything it asked for, at the smallest view distance, which
    /// is quick to generate.
    fn load(r: &mut Runner<Sandbox>) {
        r.input_param(id_of(r, "sandbox:view_distance"), VIEW_DISTANCE.0);
        r.step();
        r.finish_loading();
    }

    fn terrain_of(r: &Runner<Sandbox>) -> &TerrainWorld {
        match &r.simulation().game().scenery {
            Scenery::Terrain(terrain) => terrain,
            Scenery::Shapes { .. } | Scenery::Rooms { .. } => panic!("not the terrain world"),
        }
    }

    fn def_of(r: &Runner<Sandbox>) -> WorldGenDef {
        terrain_of(r).def(r.simulation().game().blocks.unwrap())
    }

    fn hills_of(def: &WorldGenDef) -> TerrainDef {
        let Land::Hills(terrain) = def.land else {
            panic!("the hills");
        };
        terrain
    }

    /// The sliders of the world, in the order they are declared in.
    fn sliders(world: &TerrainWorld) -> Vec<Slider> {
        let land = match world.shape {
            Shape::Hills {
                amplitude,
                wavelength,
                octaves,
                roughness,
            } => vec![amplitude, wavelength, octaves, roughness],
            Shape::Biomes {
                size,
                blend,
                trees,
                sea,
                sea_level,
                sea_size,
                islands,
                villages,
                stages: _,
            } => vec![
                size, blend, trees, sea, sea_level, sea_size, islands, villages,
            ],
        };
        [world.seed]
            .into_iter()
            .chain(land)
            .chain([world.view_distance])
            .collect()
    }

    pub(crate) fn id_of(r: &Runner<Sandbox>, name: &str) -> ParamId {
        let params = r.simulation().params();
        sliders(terrain_of(r))
            .into_iter()
            .filter_map(|slider| slider.id)
            .find(|id| params[id.index()].name == name)
            .unwrap()
    }

    /// The centre's heights with `name` set to `value` before the first tick.
    fn heights_with(name: &str, value: f32) -> Vec<Option<i64>> {
        let mut r = runner();
        r.input_param(id_of(&r, name), value);
        load(&mut r);
        centre_heights(&r)
    }

    /// A terrain's game after one tick, made with `options` on top of
    /// `opening`'s.
    fn created(opening: Opening, options: &[(&str, &str)]) -> Runner<Sandbox> {
        let options = options.iter().fold(
            crate::options(WorldKind::Terrain, opening),
            |options, &(name, text)| options.with(name, text),
        );
        let mut r = Runner::new(crate::create(&options), TickRate::DEFAULT).unwrap();
        r.step();
        r
    }

    /// The octaves generated and the radius streamed.
    fn octaves_and_radius(r: &Runner<Sandbox>) -> (u8, u32) {
        let terrain = terrain_of(r);
        let area = terrain.area(START.position);
        (hills_of(&def_of(r)).octaves, area.radius)
    }

    #[test]
    fn the_options_set_the_sliders_the_terrain_starts_at() {
        let defaults = (OCTAVES.2 as u8, VIEW_DISTANCE.2 as u32);
        for opening in [Opening::View, Opening::Benchmark, Opening::Mountains] {
            assert_eq!(octaves_and_radius(&created(opening, &[])), defaults);
            let r = created(opening, &[("octaves", "8"), ("view_distance", "16")]);
            assert_eq!(octaves_and_radius(&r), (8, 16), "{opening:?}");
        }
        // One leaves the other at its default.
        let r = created(Opening::View, &[("view_distance", "6")]);
        assert_eq!(octaves_and_radius(&r), (OCTAVES.2 as u8, 6));
    }

    #[test]
    fn a_slider_option_is_kept_in_range_and_ignored_if_it_is_no_number() {
        let r = created(Opening::View, &[("octaves", "99"), ("view_distance", "-3")]);
        assert_eq!(octaves_and_radius(&r), (8, 4));
        for text in ["", "many", "NaN", "inf"] {
            let r = created(Opening::View, &[("octaves", text), ("view_distance", text)]);
            assert_eq!(
                octaves_and_radius(&r),
                (OCTAVES.2 as u8, VIEW_DISTANCE.2 as u32),
                "{text}"
            );
        }
    }

    fn biomes_runner() -> Runner<Sandbox> {
        Runner::new(Sandbox::new(WorldKind::Biomes), TickRate::DEFAULT).unwrap()
    }

    fn layout_of(def: &WorldGenDef) -> BiomeLayout {
        let Land::Biomes(layout) = def.land else {
            panic!("the biomes");
        };
        layout
    }

    #[test]
    fn the_biomes_world_declares_its_parameters_after_the_others() {
        let r = biomes_runner();
        let params = r.simulation().params();
        assert_eq!(params.len(), 19);
        for (def, (name, min, max, default)) in params.iter().skip(7).zip([
            ("sandbox:seed", 0.0, 999.0, 7.0),
            ("sandbox:biome_size", 256.0, 8192.0, 1024.0),
            ("sandbox:biome_blend", 0.01, 0.5, 0.12),
            ("sandbox:trees", 0.0, 2.0, 1.0),
            ("sandbox:sea", 0.0, 0.95, 0.4),
            ("sandbox:sea_level", 0.0, 128.0, 62.0),
            ("sandbox:sea_size", 512.0, 8192.0, 3000.0),
            ("sandbox:islands", 0.0, 1.0, 1.0),
            ("sandbox:villages", 0.0, 1.0, 1.0),
            ("sandbox:view_distance", 4.0, 16.0, 12.0),
            ("sandbox:shout", 1.0, 100.0, 20.0),
            ("sandbox:blast", 2.0, 128.0, 16.0),
        ]) {
            assert_eq!(def.name, name);
            assert_eq!((def.min, def.max, def.default), (min, max, default));
        }
    }

    /// Each slider of the biomes reaches the definition asked for, the seed
    /// rounded, and a new one regenerates the ground around the camera.
    #[test]
    fn each_slider_of_the_biomes_reaches_the_definition() {
        // 8 chunks reach the ground from the start's height.
        let mut r = biomes_runner();
        r.input_param(id_of(&r, "sandbox:view_distance"), 8.0);
        r.step();
        r.finish_loading();
        let before = def_of(&r);
        assert_eq!(before.seed, 7);
        let layout = layout_of(&before);
        assert_eq!(
            (layout.size, layout.blend, layout.trees),
            (1024.0, 0.12, 1.0)
        );
        assert_eq!(layout.sea, Some(default_sea(r.simulation().game())));
        // Over the plains of the start, above what they and the mountains near
        // reach.
        let ground = |r: &Runner<Sandbox>| -> Vec<BlockId> {
            let at = BIOMES_START.position.floor().as_i64vec3();
            (0..320)
                .map(|y| r.world().block(WorldPos::new(at.x, y, at.z)))
                .collect()
        };
        let first = ground(&r);
        assert!(first.iter().any(|&block| block != BlockId::AIR));
        r.input_param(id_of(&r, "sandbox:seed"), 8.4);
        r.input_param(id_of(&r, "sandbox:biome_size"), 2048.0);
        r.input_param(id_of(&r, "sandbox:biome_blend"), 0.3);
        r.input_param(id_of(&r, "sandbox:trees"), 1.5);
        r.input_param(id_of(&r, "sandbox:sea"), 0.2);
        r.input_param(id_of(&r, "sandbox:sea_level"), 90.0);
        r.input_param(id_of(&r, "sandbox:sea_size"), 1000.0);
        r.step();
        r.finish_loading();
        let after = def_of(&r);
        let layout = layout_of(&after);
        assert_eq!((after.seed, layout.size, layout.blend), (8, 2048.0, 0.3));
        assert_eq!(layout.trees.to_bits(), 1.5_f32.to_bits());
        assert_eq!(
            layout.sea,
            Some(SeaDef {
                level: 90.0,
                share: 0.2,
                size: 1000.0,
                ..default_sea(r.simulation().game())
            })
        );
        assert_ne!(ground(&r), first);
    }

    /// The sea the biomes ask for with the sliders at their defaults.
    fn default_sea(game: &Sandbox) -> SeaDef {
        let blocks = game.blocks.unwrap();
        SeaDef {
            level: 62.0,
            share: 0.4,
            size: 3000.0,
            coast: 160.0,
            depth: 30.0,
            beach_height: 2,
            water: blocks.water,
            floor: blocks.sand,
            beach: blocks.sand,
        }
    }

    /// A stage is listed while its slider is above 0, with the slider's value:
    /// the villages, before the trees, and the islands, after them. With the
    /// villages at 0 the definition is the one of M23a, with the islands alone,
    /// and with both at 0 that of M22a, with no stage.
    #[test]
    fn the_stages_at_zero_give_the_definitions_from_before_them() {
        let mut r = biomes_runner();
        let stages_at = |r: &mut Runner<Sandbox>, villages, islands| {
            r.input_param(id_of(r, "sandbox:villages"), villages);
            r.input_param(id_of(r, "sandbox:islands"), islands);
            r.step();
            def_of(r).stages
        };
        let used = |stage, place, value| StageUse {
            stage: StageId::new(stage),
            place,
            values: vec![value],
        };
        for value in [1.0, 0.25] {
            let islands = used(0, Place::AfterTrees, value);
            let villages = used(1, Place::BeforeTrees, value);
            assert_eq!(
                stages_at(&mut r, value, value),
                [villages.clone(), islands.clone()]
            );
            assert_eq!(stages_at(&mut r, 0.0, value), [islands]);
            assert_eq!(stages_at(&mut r, value, 0.0), [villages]);
        }
        stages_at(&mut r, 0.0, 0.0);
        assert_eq!(
            def_of(&r),
            WorldGenDef {
                seed: 7,
                land: Land::Biomes(BiomeLayout {
                    size: 1024.0,
                    blend: 0.12,
                    trees: 1.0,
                    sea: Some(default_sea(r.simulation().game())),
                }),
                stages: Vec::new()
            }
        );
    }

    /// The stages are declared in the world that has their sliders, and their code
    /// is given there alone.
    #[test]
    fn only_the_biomes_declare_stages() {
        for world in WorldKind::ALL {
            let mut setup = Setup::new(TickRate::DEFAULT);
            let mut game = Sandbox::new(world);
            hive::Game::init(&mut game, &mut setup).unwrap();
            let wanted: &[_] = match world {
                WorldKind::Biomes => &[islands::declaration(), villages::declaration()],
                _ => &[],
            };
            assert_eq!(setup.into_declarations().stages, wanted, "{world:?}");
            assert_eq!(hive::Game::stages(&game).is_some(), !wanted.is_empty());
        }
    }

    /// With `sandbox:sea` and the two stages at 0 the definition is the one of
    /// M21, with no sea and no stage.
    #[test]
    fn the_sea_at_zero_gives_the_definition_of_m21() {
        let mut r = biomes_runner();
        for name in ["sandbox:sea", "sandbox:islands", "sandbox:villages"] {
            r.input_param(id_of(&r, name), 0.0);
        }
        r.step();
        assert_eq!(
            def_of(&r),
            WorldGenDef {
                seed: 7,
                land: Land::Biomes(BiomeLayout {
                    size: 1024.0,
                    blend: 0.12,
                    trees: 1.0,
                    sea: None,
                }),
                stages: Vec::new()
            }
        );
    }

    /// The top block of the column at `(x, z)` below y = 320, and its height.
    fn top(r: &Runner<Sandbox>, x: i64, z: i64) -> (i64, BlockId) {
        (0..320)
            .rev()
            .map(|y| (y, r.world().block(WorldPos::new(x, y, z))))
            .find(|&(_, block)| block != BlockId::AIR)
            .unwrap_or_else(|| panic!("nothing at {x}, {z}"))
    }

    /// The biomes' world flying at `view`, at `distance` chunks, all loaded.
    fn biomes_at(view: &str, distance: &str) -> Runner<Sandbox> {
        let asked = crate::options(WorldKind::Biomes, Opening::View)
            .with("view_distance", distance)
            .with("view", view);
        let mut r = Runner::new(crate::create(&asked), TickRate::DEFAULT).unwrap();
        r.step();
        r.finish_loading();
        r
    }

    /// Under the camera of the start is land, and the sea and a beach are in
    /// view of it, within the 384 blocks of the default view distance.
    #[test]
    fn the_start_is_land_near_the_sea_and_a_beach() {
        let start = BIOMES_START.position.floor().as_i64vec3();
        let r = biomes_at(&format!("{},140,{},0,0", start.x, start.z), "12");
        let blocks = r.simulation().game().blocks.unwrap();
        assert_ne!(top(&r, start.x, start.z).1, blocks.water);
        let near = |wanted: &dyn Fn(i64, BlockId) -> bool| {
            (-300..=300_i64).step_by(8).any(|dx| {
                (-300..=0_i64).step_by(8).any(|dz| {
                    // A circle, which is loaded at every height of the ground.
                    dx * dx + dz * dz <= 300 * 300 && {
                        let (height, block) = top(&r, start.x + dx, start.z + dz);
                        wanted(height, block)
                    }
                })
            })
        };
        assert!(near(&|height, block| block == blocks.water && height == 62));
        assert!(near(
            &|height, block| block == blocks.sand && (62..=64).contains(&height)
        ));
    }

    /// A body put on a beach walks off it onto the water, which is solid: it
    /// stands on the top of the sea.
    #[test]
    fn a_player_walks_from_the_beach_onto_the_water() {
        let r = biomes_at("520,120,300,0,0", "4");
        let blocks = r.simulation().game().blocks.unwrap();
        // The water's edge along -X: a beach column with water west of it.
        let edge = (480..580)
            .find(|&x| top(&r, x - 1, 300).1 == blocks.water && top(&r, x, 300).1 == blocks.sand)
            .expect("a beach by the water");
        let (height, _) = top(&r, edge + 3, 300);
        let eyes = Body::at(Vec3::new(edge as f32 + 3.5, (height + 1) as f32, 300.5)).eyes();
        // Looking -X.
        let view = format!(
            "{},{},{},{},0",
            eyes.x,
            eyes.y,
            eyes.z,
            std::f32::consts::FRAC_PI_2
        );
        let mut r = biomes_at(&view, "4");
        r.input_button(hive::Button::G, true, false);
        r.input_button(hive::Button::G, false, false);
        for _ in 0..4 {
            r.step();
        }
        assert_eq!(r.simulation().game().mode, Mode::Walking);
        assert!(r.simulation().game().body.unwrap().on_ground);
        r.input_button(hive::Button::W, true, false);
        for _ in 0..60 {
            r.step();
            r.finish_loading();
        }
        r.input_button(hive::Button::W, false, false);
        for _ in 0..30 {
            r.step();
        }
        let body = r.simulation().game().body.unwrap();
        assert!(body.position.x < (edge - 1) as f32, "{body:?} from {edge}");
        assert!(body.on_ground);
        // The top of the water's block, at the level 62.
        assert_eq!(body.position.y.to_bits(), 63.0_f32.to_bits());
        let under = body.position.floor().as_i64vec3();
        assert_eq!(
            r.world().block(WorldPos::new(under.x, 62, under.z)),
            blocks.water
        );
    }

    /// The options of a biomes game take the view distance; it has no octaves,
    /// no scene of mountains, no blast and no view of the sky of its own.
    #[test]
    fn the_biomes_take_the_view_distance_and_no_scene_of_the_hills() {
        for opening in [Opening::Mountains, Opening::Blast, Opening::Sky] {
            let options = crate::options(WorldKind::Biomes, opening)
                .with("octaves", "8")
                .with("view_distance", "6");
            let game = crate::create(&options);
            assert_eq!(game.position, BIOMES_START.position, "{opening:?}");
            let Scenery::Terrain(terrain) = &game.scenery else {
                panic!("the biomes are generated");
            };
            assert!(!terrain.is_hills() && !terrain.blast, "{opening:?}");
            assert_eq!(terrain.area(game.position).radius, 6);
        }
    }

    #[test]
    fn the_terrain_world_declares_its_parameters_after_the_others() {
        let r = runner();
        let params = r.simulation().params();
        assert_eq!(params.len(), 15);
        for (def, (name, min, max, default)) in params.iter().zip([
            ("sandbox:saturation", 0.0, 1.0, 0.6),
            ("sandbox:value", 0.0, 1.0, 0.8),
            ("sandbox:speed", 1.0, 50.0, 25.0),
            ("sandbox:sensitivity", 0.0001, 0.01, 0.002),
            ("sandbox:walk_speed", 1.0, 20.0, 4.5),
            ("sandbox:jump_height", 0.0, 10.0, 1.25),
            ("sandbox:gravity", 1.0, 100.0, 32.0),
            ("sandbox:seed", 0.0, 999.0, 7.0),
            ("sandbox:amplitude", 0.0, 512.0, 56.0),
            ("sandbox:wavelength", 32.0, 2048.0, 160.0),
            ("sandbox:octaves", 1.0, 8.0, 5.0),
            ("sandbox:roughness", 0.0, 1.0, 0.5),
            ("sandbox:view_distance", 4.0, 16.0, 12.0),
            ("sandbox:shout", 1.0, 100.0, 20.0),
            ("sandbox:blast", 2.0, 128.0, 16.0),
        ]) {
            assert_eq!(def.name, name);
            assert_eq!((def.min, def.max, def.default), (min, max, default));
        }
    }

    /// The loaded ground has grass on top, then 3 of dirt, then stone, and
    /// solid ground at y = 0.
    #[test]
    fn the_terrain_around_the_camera_has_grass_on_top() {
        let mut r = runner();
        let Blocks {
            grass, dirt, stone, ..
        } = r.simulation().game().blocks.unwrap();
        // 8 chunks: the camera is 4 chunks above y = 0, where the sphere of
        // chunks within 9 is still 8 wide.
        r.input_param(id_of(&r, "sandbox:view_distance"), 8.0);
        r.step();
        r.finish_loading();
        // The camera's chunk is (0, 4, 6); 3 chunks either way is well inside.
        for x in -96..96 {
            for z in 96..288 {
                let top = height(&r, x, z).unwrap_or_else(|| panic!("nothing at {x}, {z}"));
                // The lowest top is at 64 - 56 = 8, so all five are at
                // y >= 0.
                for (depth, want) in [grass, dirt, dirt, dirt, stone].into_iter().enumerate() {
                    let y = top - depth as i64;
                    let got = r.world().block(WorldPos::new(x, y, z));
                    assert_eq!(got, want, "{x}, {y}, {z}");
                }
                assert_ne!(r.world().block(WorldPos::new(x, 0, z)), BlockId::AIR);
            }
        }
    }

    #[test]
    fn the_view_distance_and_the_camera_say_what_is_loaded() {
        let mut r = runner();
        r.step();
        r.finish_loading();
        // The default, 12 chunks from the camera's chunk, (0, 4, 6): the chunks
        // within 13 are loaded.
        let column = |x: i64, z: i64| WorldPos::new(x * 32, 4 * 32, z * 32);
        assert!(r.world().is_loaded(column(13, 6)));
        assert!(!r.world().is_loaded(column(14, 6)));
        // In y too: 13 chunks up and down, and no further.
        let at_height = |y: i64| WorldPos::new(0, y * 32, 6 * 32);
        assert!(r.world().is_loaded(at_height(17)) && r.world().is_loaded(at_height(-9)));
        assert!(!r.world().is_loaded(at_height(18)) && !r.world().is_loaded(at_height(-10)));
        load(&mut r);
        // 4 chunks, and what is beyond 6 has left.
        assert!(r.world().is_loaded(column(5, 6)));
        assert!(!r.world().is_loaded(column(7, 6)));
        // The centre follows the camera: a long flight forward, towards -Z.
        assert!(!r.world().is_loaded(column(0, -5)));
        for _ in 0..300 {
            fly(&mut r, &[hive::Button::W], Vec2::ZERO);
        }
        r.finish_loading();
        let camera = camera_of(&r, 1.0, Vec2::ZERO).position;
        let under = WorldPos::from(camera.floor().as_i64vec3());
        assert!(r.world().is_loaded(under), "{camera}");
        assert!(!r.world().is_loaded(column(0, 9)), "{camera}");
    }

    /// Blocks the player broke and placed are still there after flying until
    /// their chunk has unloaded, and back.
    #[test]
    fn an_edit_in_the_terrain_survives_a_round_trip() {
        let mut game = Sandbox::new(WorldKind::Terrain);
        // Above flat ground, whose top is near `BASE_HEIGHT`, looking down and
        // a little forward, so that strafing is level.
        let eye = Vec3::new(0.5, BASE_HEIGHT + 5.0, 200.5);
        (game.position, game.previous_position) = (eye, eye);
        (game.yaw, game.pitch) = crate::looking(eye, eye + Vec3::new(0.0, -5.0, -1.0));
        let mut r = Runner::new(game, TickRate::DEFAULT).unwrap();
        r.input_param(id_of(&r, "sandbox:amplitude"), 0.0);
        let speed = r.simulation().game().params.unwrap().speed;
        r.input_param(speed, 50.0);
        load(&mut r);

        let tap = |r: &mut Runner<Sandbox>, button| {
            r.input_button(button, true, false);
            r.input_button(button, false, false);
            r.step();
        };
        let target = |r: &Runner<Sandbox>| {
            // Alpha 1: where the camera is after the last tick.
            let camera = camera_of(r, 1.0, Vec2::ZERO);
            r.world()
                .raycast(&hive::Ray {
                    origin: camera.position,
                    direction: camera.forward(),
                    reach: 8.0,
                })
                .expect("the ground is in reach")
        };
        let broken = target(&r).block;
        tap(&mut r, hive::Button::MouseLeft);
        // Two blocks to the side, a brick on the ground.
        for _ in 0..2 {
            fly(&mut r, &[hive::Button::D], Vec2::ZERO);
        }
        let placed = target(&r).before.expect("the camera is above the ground");
        tap(&mut r, hive::Button::Digit3);
        tap(&mut r, hive::Button::MouseRight);
        let brick = r.simulation().game().blocks.unwrap().brick;
        let edited = |r: &Runner<Sandbox>| {
            assert_eq!(r.world().block(broken), BlockId::AIR);
            assert_eq!(r.world().block(placed), brick);
        };
        edited(&r);

        // 60 ticks at 200 m/s are 400 m: beyond the 6 chunks that stay loaded.
        let sweep = |r: &mut Runner<Sandbox>, key| {
            for _ in 0..60 {
                fly(r, &[key, hive::Button::E], Vec2::ZERO);
            }
            r.finish_loading();
        };
        sweep(&mut r, hive::Button::D);
        assert!(!r.world().is_loaded(broken) && !r.world().is_loaded(placed));
        sweep(&mut r, hive::Button::A);
        assert!(r.world().is_loaded(broken) && r.world().is_loaded(placed));
        edited(&r);
    }

    #[test]
    fn each_slider_reaches_the_generator() {
        let mut base = runner();
        load(&mut base);
        let base = centre_heights(&base);
        for (name, value, read) in [
            (
                "sandbox:seed",
                8.0,
                (|d: &WorldGenDef| d.seed as f32) as fn(&WorldGenDef) -> f32,
            ),
            ("sandbox:amplitude", 20.0, |d| hills_of(d).amplitude),
            ("sandbox:wavelength", 64.0, |d| hills_of(d).wavelength),
            ("sandbox:octaves", 1.0, |d| f32::from(hills_of(d).octaves)),
            ("sandbox:roughness", 1.0, |d| hills_of(d).roughness),
        ] {
            let mut r = runner();
            load(&mut r);
            r.input_param(id_of(&r, name), value);
            load(&mut r);
            assert_eq!(read(&def_of(&r)).to_bits(), value.to_bits(), "{name}");
            assert_ne!(centre_heights(&r), base, "{name} changes the terrain");
        }
    }

    /// The sliders of the scene are still its own after the first tick, which
    /// hands every parameter's value to the game.
    #[test]
    fn the_mountains_keep_their_sliders_through_the_first_tick() {
        let mut r = Runner::new(
            Sandbox::new(WorldKind::Terrain).overlooking_mountains(),
            TickRate::DEFAULT,
        )
        .unwrap();
        r.step();
        let def = def_of(&r);
        assert_eq!(
            (
                def.seed,
                hills_of(&def).amplitude,
                hills_of(&def).wavelength
            ),
            (7, 400.0, 1024.0)
        );
        assert_eq!(camera_of(&r, 1.0, Vec2::ZERO).position, MOUNTAINS.position);
    }

    #[test]
    fn the_integer_sliders_are_rounded() {
        for (name, fraction, whole, other) in [
            ("sandbox:seed", 7.6, 8.0, 7.0),
            ("sandbox:seed", 8.4, 8.0, 9.0),
            ("sandbox:octaves", 2.6, 3.0, 2.0),
            ("sandbox:octaves", 3.4, 3.0, 4.0),
        ] {
            let rounded = heights_with(name, fraction);
            assert_eq!(rounded, heights_with(name, whole), "{name} {fraction}");
            assert_ne!(rounded, heights_with(name, other), "{name} {fraction}");
        }
    }

    #[test]
    fn the_camera_starts_above_the_highest_block_looking_at_the_terrain() {
        let mut r = runner();
        let camera: Camera = camera_of(&r, 0.0, Vec2::ZERO);
        assert_eq!(camera.position, START.position);
        let highest = BASE_HEIGHT + AMPLITUDE.2;
        assert!(camera.position.y > highest + 1.0);
        assert!(
            camera
                .forward()
                .dot((START.target - START.position).normalize())
                > 0.9999
        );
        assert!(camera.forward().y < 0.0);
        // It flies at the terrain's default speed from the first tick.
        fly(&mut r, &[hive::Button::W], Vec2::ZERO);
        let moved = (camera_of(&r, 1.0, Vec2::ZERO).position - START.position).length();
        assert!((moved - 25.0 / 30.0).abs() < 1e-4, "{moved}");
    }
}
