//! The sandbox's terrain world: the area it asks the engine to generate, the
//! five sliders that shape it and where its camera starts. The engine does the
//! generating (ADR 0018); the game only says how, on every tick, from the
//! sliders' values.

use hive::math::Vec3;
use hive::{
    ChunkArea, ChunkPos, ParamId, Setup, SetupError, TerrainDef, TickInput, World, WorldGenDef,
};

use super::{Blocks, Start};

/// The area, in chunks, both corners included: 16 x 4 x 16 chunks, 1024 of
/// them, so 512 x 512 m of ground around the origin and 128 m of height.
const AREA_MIN: (i32, i32, i32) = (-8, 0, -8);
const AREA_MAX: (i32, i32, i32) = (7, 3, 7);

/// The height the noise swings around: the middle of the area's 128 blocks.
const BASE_HEIGHT: f32 = 64.0;

/// Blocks of dirt under the grass.
const SOIL_DEPTH: u8 = 3;

/// Ranges and defaults of `sandbox:seed`, `sandbox:amplitude` (blocks),
/// `sandbox:wavelength` (blocks, of the first octave), `sandbox:octaves` and
/// `sandbox:roughness`, set by the M6 plan. With `BASE_HEIGHT` and at most 63
/// blocks of amplitude every height is in 1..=127, inside the area. Seed and
/// octaves are integers behind a slider of `f32`, rounded by `def`.
const SEED: (f32, f32, f32) = (0.0, 999.0, 7.0);
const AMPLITUDE: (f32, f32, f32) = (0.0, 63.0, 56.0);
const WAVELENGTH: (f32, f32, f32) = (32.0, 512.0, 160.0);
const OCTAVES: (f32, f32, f32) = (1.0, 8.0, 5.0);
const ROUGHNESS: (f32, f32, f32) = (0.0, 1.0, 0.5);

/// Where the camera starts: above every height the sliders allow (127), behind
/// the middle of the area, looking down at it. It flies 25 m/s, which crosses
/// the 512 m in about 20 seconds.
pub(super) const START: Start = Start {
    position: Vec3::new(0.0, 140.0, 200.0),
    target: Vec3::new(0.0, 60.0, 0.0),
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
}

/// The sliders' values as of the last tick that changed them.
#[derive(Debug)]
pub(super) struct TerrainWorld {
    seed: f32,
    amplitude: f32,
    wavelength: f32,
    octaves: f32,
    roughness: f32,
    /// Declared by `declare`; `None` before it.
    params: Option<Params>,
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
            params: None,
        }
    }

    /// Declares the five sliders.
    ///
    /// # Errors
    ///
    /// Those of [`Setup::param`].
    pub(super) fn declare(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
        let mut param = |name: &str, (min, max, default): (f32, f32, f32)| {
            setup.param(name, min..=max, default)
        };
        self.params = Some(Params {
            seed: param("sandbox:seed", SEED)?,
            amplitude: param("sandbox:amplitude", AMPLITUDE)?,
            wavelength: param("sandbox:wavelength", WAVELENGTH)?,
            octaves: param("sandbox:octaves", OCTAVES)?,
            roughness: param("sandbox:roughness", ROUGHNESS)?,
        });
        Ok(())
    }

    /// Takes the sliders that changed and asks for the terrain they describe.
    ///
    /// It asks on every tick: the engine ignores a request it already has, and
    /// a changed one starts again from the centre.
    pub(super) fn tick(&mut self, input: &TickInput, blocks: Blocks, world: &mut World) {
        if let Some(params) = self.params {
            for (value, id) in [
                (&mut self.seed, params.seed),
                (&mut self.amplitude, params.amplitude),
                (&mut self.wavelength, params.wavelength),
                (&mut self.octaves, params.octaves),
                (&mut self.roughness, params.roughness),
            ] {
                if let Some(changed) = input.param(id) {
                    *value = changed;
                }
            }
        }
        // The blocks are declared and the area is 1024 chunks, so neither of
        // the two refusals can happen.
        let asked = world.generate(&self.def(blocks), area());
        debug_assert!(asked.is_ok(), "{asked:?}");
    }

    /// The definition the sliders describe, with grass over dirt over stone.
    pub(super) fn def(&self, blocks: Blocks) -> WorldGenDef {
        WorldGenDef {
            // The engine keeps a slider within its range, so the casts of the
            // rounded values are exact.
            seed: self.seed.round() as u64,
            terrain: TerrainDef {
                base_height: BASE_HEIGHT,
                amplitude: self.amplitude,
                wavelength: self.wavelength,
                octaves: self.octaves.round() as u8,
                roughness: self.roughness,
                soil_depth: SOIL_DEPTH,
                surface: blocks.grass,
                soil: blocks.dirt,
                rock: blocks.stone,
            },
        }
    }
}

/// The area generated: 1024 chunks.
fn area() -> ChunkArea {
    let corner = |(x, y, z)| ChunkPos::new(x, y, z).expect("a small constant position is valid");
    ChunkArea::new(corner(AREA_MIN), corner(AREA_MAX))
}

#[cfg(test)]
mod tests {
    use hive::math::Vec2;
    use hive::{BlockId, Camera, Runner, TickRate, WorldPos};

    use super::*;
    use crate::tests::{camera_of, fly};
    use crate::{Sandbox, Scenery, WorldKind};

    fn runner() -> Runner<Sandbox> {
        Runner::new(Sandbox::new(WorldKind::Terrain), TickRate::DEFAULT).unwrap()
    }

    /// The highest block of the column at `(x, z)` in the area's height, if any.
    fn height(r: &Runner<Sandbox>, x: i32, z: i32) -> Option<i32> {
        (0..128)
            .rev()
            .find(|&y| r.world().block(WorldPos::new(x, y, z)) != BlockId::AIR)
    }

    /// The heights on a grid over the 4 x 4 columns of chunks at the centre,
    /// which are the ones the first tick of a request generates.
    fn centre_heights(r: &Runner<Sandbox>) -> Vec<Option<i32>> {
        (-64..64)
            .step_by(7)
            .flat_map(|x| (-64..64).step_by(7).map(move |z| (x, z)))
            .map(|(x, z)| height(r, x, z))
            .collect()
    }

    fn terrain_of(r: &Runner<Sandbox>) -> &TerrainWorld {
        match &r.simulation().game().scenery {
            Scenery::Terrain(terrain) => terrain,
            Scenery::Shapes { .. } => panic!("not the terrain world"),
        }
    }

    fn def_of(r: &Runner<Sandbox>) -> WorldGenDef {
        terrain_of(r).def(r.simulation().game().blocks.unwrap())
    }

    fn id_of(r: &Runner<Sandbox>, name: &str) -> ParamId {
        let params = r.simulation().params();
        let params_of = terrain_of(r).params.unwrap();
        let ids = [
            params_of.seed,
            params_of.amplitude,
            params_of.wavelength,
            params_of.octaves,
            params_of.roughness,
        ];
        ids.into_iter()
            .find(|id| params[id.index()].name == name)
            .unwrap()
    }

    /// The centre's heights with `name` set to `value` before the first tick.
    fn heights_with(name: &str, value: f32) -> Vec<Option<i32>> {
        let mut r = runner();
        r.input_param(id_of(&r, name), value);
        r.step();
        centre_heights(&r)
    }

    #[test]
    fn the_terrain_world_declares_its_parameters_after_the_others() {
        let r = runner();
        let params = r.simulation().params();
        assert_eq!(params.len(), 9);
        for (def, (name, min, max, default)) in params.iter().zip([
            ("sandbox:saturation", 0.0, 1.0, 0.6),
            ("sandbox:value", 0.0, 1.0, 0.8),
            ("sandbox:speed", 1.0, 50.0, 25.0),
            ("sandbox:sensitivity", 0.0001, 0.01, 0.002),
            ("sandbox:seed", 0.0, 999.0, 7.0),
            ("sandbox:amplitude", 0.0, 63.0, 56.0),
            ("sandbox:wavelength", 32.0, 512.0, 160.0),
            ("sandbox:octaves", 1.0, 8.0, 5.0),
            ("sandbox:roughness", 0.0, 1.0, 0.5),
        ]) {
            assert_eq!(def.name, name);
            assert_eq!((def.min, def.max, def.default), (min, max, default));
        }
    }

    /// 1024 chunks at 64 a tick: after 16 ticks every column of the 512 x 512
    /// has grass on top, then 3 of dirt, then stone, and solid ground at y = 0;
    /// after 15 the last columns are still missing.
    #[test]
    fn the_area_is_complete_after_16_ticks_with_grass_on_top() {
        let mut r = runner();
        let Blocks {
            grass, dirt, stone, ..
        } = r.simulation().game().blocks.unwrap();
        for _ in 0..15 {
            r.step();
        }
        // The last columns are the four corners, the furthest from the centre.
        assert_eq!(height(&r, 255, 255), None);
        r.step();
        for x in -256..256 {
            for z in -256..256 {
                let top = height(&r, x, z).unwrap_or_else(|| panic!("nothing at {x}, {z}"));
                // The lowest top is at 64 - 56 = 8, so all five are at
                // y >= 0.
                for (depth, want) in [grass, dirt, dirt, dirt, stone].into_iter().enumerate() {
                    let y = top - depth as i32;
                    let got = r.world().block(WorldPos::new(x, y, z));
                    assert_eq!(got, want, "{x}, {y}, {z}");
                }
                assert_ne!(r.world().block(WorldPos::new(x, 0, z)), BlockId::AIR);
            }
        }
        assert_eq!(height(&r, 256, 0), None, "nothing outside the area");
    }

    #[test]
    fn each_slider_reaches_the_generator() {
        let mut base = runner();
        base.step();
        let base = centre_heights(&base);
        for (name, value, read) in [
            (
                "sandbox:seed",
                8.0,
                (|d: WorldGenDef| d.seed as f32) as fn(WorldGenDef) -> f32,
            ),
            ("sandbox:amplitude", 20.0, |d| d.terrain.amplitude),
            ("sandbox:wavelength", 64.0, |d| d.terrain.wavelength),
            ("sandbox:octaves", 1.0, |d| f32::from(d.terrain.octaves)),
            ("sandbox:roughness", 1.0, |d| d.terrain.roughness),
        ] {
            let mut r = runner();
            r.step();
            r.input_param(id_of(&r, name), value);
            r.step();
            assert_eq!(read(def_of(&r)).to_bits(), value.to_bits(), "{name}");
            assert_ne!(centre_heights(&r), base, "{name} changes the terrain");
        }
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
        let highest = BASE_HEIGHT + AMPLITUDE.1;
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
