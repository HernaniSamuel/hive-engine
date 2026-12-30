//! The sandbox's terrain world: the area it asks the engine to stream around
//! the camera, the sliders that shape it and say how far it reaches, and where
//! its camera starts. The engine does the generating (ADR 0025); the game only
//! says what and where, on every tick.

use hive_api::math::Vec3;
use hive_api::{
    Land, ParamId, Setup, SetupError, StreamArea, TerrainDef, TickInput, World, WorldGenDef,
    WorldPos,
};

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

/// The view of the scene `mountains`, set by the M8b plan: with its sliders
/// ([`TerrainWorld::mountains`]) and the default seed, the ground under the
/// camera is near y = -100 and the heights in view run from about -100 to 130
/// (measured).
pub(super) const MOUNTAINS: Start = Start {
    position: Vec3::new(0.0, 60.0, 128.0),
    target: Vec3::new(-160.0, 40.0, -160.0),
    speed: 25.0,
};

/// The parameters the world declares in `init`.
#[derive(Clone, Copy, Debug)]
struct Params {
    seed: ParamId,
    amplitude: ParamId,
    wavelength: ParamId,
    octaves: ParamId,
    roughness: ParamId,
    view_distance: ParamId,
}

/// The sliders' values as of the last tick that changed them.
#[derive(Debug)]
pub(super) struct TerrainWorld {
    seed: f32,
    amplitude: f32,
    wavelength: f32,
    octaves: f32,
    roughness: f32,
    view_distance: f32,
    /// Declared by `declare`; `None` before it.
    params: Option<Params>,
    /// Set in the scene `blast` until the first tick has given its orders.
    pub(super) blast: bool,
}

impl TerrainWorld {
    /// The sliders at their defaults, not yet declared.
    pub(super) fn new() -> Self {
        Self {
            seed: SEED.2,
            amplitude: AMPLITUDE.2,
            wavelength: WAVELENGTH.2,
            octaves: OCTAVES.2,
            roughness: ROUGHNESS.2,
            view_distance: VIEW_DISTANCE.2,
            params: None,
            blast: false,
        }
    }

    /// The sliders of the scene `mountains`: amplitude 400 and wavelength
    /// 1024 (the M8b plan), the others at their defaults.
    pub(super) fn mountains() -> Self {
        Self {
            amplitude: 400.0,
            wavelength: 1024.0,
            ..Self::new()
        }
    }

    /// Makes the values given the sliders' defaults, each brought into its
    /// slider's range, before [`declare`](Self::declare) declares them.
    pub(super) fn start_at(&mut self, octaves: Option<f32>, view_distance: Option<f32>) {
        if let Some(value) = octaves {
            self.octaves = value.clamp(OCTAVES.0, OCTAVES.1);
        }
        if let Some(value) = view_distance {
            self.view_distance = value.clamp(VIEW_DISTANCE.0, VIEW_DISTANCE.1);
        }
    }

    /// Declares the six sliders, each with the value the world holds as its
    /// default, which the first tick hands back.
    ///
    /// # Errors
    ///
    /// Those of [`Setup::param`].
    pub(super) fn declare(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
        let mut param = |name: &str, (min, max, _): (f32, f32, f32), default: f32| {
            setup.param(name, min..=max, default)
        };
        self.params = Some(Params {
            seed: param("sandbox:seed", SEED, self.seed)?,
            amplitude: param("sandbox:amplitude", AMPLITUDE, self.amplitude)?,
            wavelength: param("sandbox:wavelength", WAVELENGTH, self.wavelength)?,
            octaves: param("sandbox:octaves", OCTAVES, self.octaves)?,
            roughness: param("sandbox:roughness", ROUGHNESS, self.roughness)?,
            view_distance: param("sandbox:view_distance", VIEW_DISTANCE, self.view_distance)?,
        });
        Ok(())
    }

    /// Takes the sliders that changed and asks for the terrain they describe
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
        if let Some(params) = self.params {
            for (value, id) in [
                (&mut self.seed, params.seed),
                (&mut self.amplitude, params.amplitude),
                (&mut self.wavelength, params.wavelength),
                (&mut self.octaves, params.octaves),
                (&mut self.roughness, params.roughness),
                (&mut self.view_distance, params.view_distance),
            ] {
                if let Some(changed) = input.param(id) {
                    *value = changed;
                }
            }
        }
        // The blocks are declared and the slider stops at 16, the largest
        // radius the engine takes, so neither of the two refusals can happen.
        let asked = world.stream(&self.def(blocks), &self.area(camera));
        debug_assert!(asked.is_ok(), "{asked:?}");
    }

    /// The chunks around the block `camera` is in.
    fn area(&self, camera: Vec3) -> StreamArea {
        StreamArea {
            center: WorldPos::from(camera.floor().as_i64vec3()),
            radius: self.view_distance.round() as u32,
        }
    }

    /// The definition the sliders describe, with grass over dirt over stone.
    pub(super) fn def(&self, blocks: Blocks) -> WorldGenDef {
        WorldGenDef {
            // The engine keeps a slider within its range, so the casts of the
            // rounded values are exact.
            seed: self.seed.round() as u64,
            land: Land::Hills(TerrainDef {
                base_height: BASE_HEIGHT,
                amplitude: self.amplitude,
                wavelength: self.wavelength,
                octaves: self.octaves.round() as u8,
                roughness: self.roughness,
                soil_depth: SOIL_DEPTH,
                surface: blocks.grass,
                soil: blocks.dirt,
                rock: blocks.stone,
            }),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use hive::math::Vec2;
    use hive::{BlockId, Camera, Runner, TickRate};

    use super::*;
    use crate::tests::{camera_of, fly};
    use crate::{Opening, Sandbox, Scenery, WorldKind};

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

    fn hills_of(def: WorldGenDef) -> TerrainDef {
        let Land::Hills(terrain) = def.land else {
            panic!("the hills");
        };
        terrain
    }

    pub(crate) fn id_of(r: &Runner<Sandbox>, name: &str) -> ParamId {
        let params = r.simulation().params();
        let params_of = terrain_of(r).params.unwrap();
        let ids = [
            params_of.seed,
            params_of.amplitude,
            params_of.wavelength,
            params_of.octaves,
            params_of.roughness,
            params_of.view_distance,
        ];
        ids.into_iter()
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
        (hills_of(def_of(r)).octaves, area.radius)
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
                (|d: WorldGenDef| d.seed as f32) as fn(WorldGenDef) -> f32,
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
            assert_eq!(read(def_of(&r)).to_bits(), value.to_bits(), "{name}");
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
            (def.seed, hills_of(def).amplitude, hills_of(def).wavelength),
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
