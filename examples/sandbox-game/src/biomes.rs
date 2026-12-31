//! The sandbox's biomes (ADR 0049): plains, desert, mountains with snow at the
//! top, tundra and forest, which the world `biomes` is made of (`terrain.rs`).
//! The engine places them by climate and blends the land where two meet (ADR
//! 0050). What grows on them is `trees.rs`'s.
//!
//! It takes only the blocks from the rest of the game, so that it can become a
//! mod of its own. They are declared in every world, as the blocks are, and a
//! world of hills has no use for them.

use hive_api::{BiomeDef, BlockId, Climate, Color, HighGround, Setup, SetupError, TerrainDef};

use super::Blocks;

/// Blocks of soil under the surface, in every biome.
const SOIL_DEPTH: u8 = 3;

/// The height from which a mountain has snow in place of its stone: the ground
/// of the mountains runs from 20 to 280, so only their upper part.
const SNOW_LINE: f32 = 170.0;

/// The shape of a biome's hills: the height they swing around and how far, the
/// width of the largest in blocks, and the noise's layers and their strength,
/// as [`TerrainDef`] says.
#[derive(Clone, Copy)]
struct Shape {
    base: f32,
    amplitude: f32,
    wavelength: f32,
    octaves: u8,
    roughness: f32,
}

/// Declares one biome: its name, map color in sRGB, climate, hills, the blocks
/// of its surface, soil and rock, and those of its high ground.
///
/// # Errors
///
/// Those of [`Setup::biome`].
fn biome(
    setup: &mut Setup,
    name: &str,
    (r, g, b): (f32, f32, f32),
    (temperature, humidity): (f32, f32),
    shape: Shape,
    [surface, soil, rock]: [BlockId; 3],
    high: Option<HighGround>,
) -> Result<(), SetupError> {
    setup.biome(BiomeDef {
        name: name.to_owned(),
        color: Color::from_srgb(r, g, b),
        climate: Climate {
            temperature,
            humidity,
        },
        land: TerrainDef {
            base_height: shape.base,
            amplitude: shape.amplitude,
            wavelength: shape.wavelength,
            octaves: shape.octaves,
            roughness: shape.roughness,
            soil_depth: SOIL_DEPTH,
            surface,
            soil,
            rock,
        },
        high,
    })
}

/// Declares the five biomes, over `blocks`.
///
/// The values are those of the tables of the M20 and, for the forest, M21
/// plans, which the pictures of the scene `biomes` kept. The colors of the
/// debug map, in sRGB, were chosen by eye: each like its biome's ground, or the
/// crowns of its trees, the five apart from each other.
///
/// # Errors
///
/// Those of [`Setup::biome`].
pub(super) fn declare(setup: &mut Setup, blocks: Blocks) -> Result<(), SetupError> {
    biome(
        setup,
        "sandbox:plains",
        (0.36, 0.66, 0.24),
        (0.55, 0.60),
        Shape {
            base: 68.0,
            amplitude: 10.0,
            wavelength: 220.0,
            octaves: 4,
            roughness: 0.45,
        },
        [blocks.grass, blocks.dirt, blocks.stone],
        None,
    )?;
    biome(
        setup,
        "sandbox:desert",
        (0.90, 0.76, 0.38),
        (0.85, 0.20),
        Shape {
            base: 72.0,
            amplitude: 16.0,
            wavelength: 140.0,
            octaves: 3,
            roughness: 0.40,
        },
        [blocks.sand, blocks.sandstone, blocks.stone],
        None,
    )?;
    biome(
        setup,
        "sandbox:mountains",
        (0.52, 0.50, 0.50),
        (0.35, 0.35),
        Shape {
            base: 150.0,
            amplitude: 130.0,
            wavelength: 420.0,
            octaves: 6,
            roughness: 0.50,
        },
        [blocks.stone, blocks.stone, blocks.stone],
        Some(HighGround {
            from: SNOW_LINE,
            surface: blocks.snow,
            soil: blocks.snow,
        }),
    )?;
    biome(
        setup,
        "sandbox:tundra",
        (0.78, 0.88, 0.95),
        (0.12, 0.60),
        Shape {
            base: 70.0,
            amplitude: 14.0,
            wavelength: 260.0,
            octaves: 4,
            roughness: 0.45,
        },
        [blocks.frost, blocks.dirt, blocks.stone],
        None,
    )?;
    biome(
        setup,
        "sandbox:forest",
        (0.10, 0.38, 0.16),
        (0.50, 0.82),
        Shape {
            base: 74.0,
            amplitude: 18.0,
            wavelength: 200.0,
            octaves: 4,
            roughness: 0.45,
        },
        [blocks.grass, blocks.dirt, blocks.stone],
        None,
    )
}

#[cfg(test)]
mod tests {
    use hive::math::Vec2;
    use hive::{BlockId, Game, Runner, Setup, TickRate, WorldPos};

    use super::*;
    use crate::tests::camera_of;
    use crate::{Mode, Opening, Sandbox, WorldKind, create, options, terrain};

    /// Picks one of the game's blocks.
    type Surface = fn(Blocks) -> BlockId;

    /// A world of biomes over the start of the camera, or over `view`, at
    /// `distance` chunks, with everything loaded.
    fn loaded(view: Option<&str>, distance: &str) -> Runner<Sandbox> {
        let mut options = options(WorldKind::Biomes, Opening::View).with("view_distance", distance);
        if let Some(view) = view {
            options = options.with("view", view);
        }
        let mut r = Runner::new(create(&options), TickRate::DEFAULT).unwrap();
        r.step();
        r.finish_loading();
        r
    }

    /// The highest block of the column at `(x, z)` below y = 320, above the
    /// highest ground.
    fn top(r: &Runner<Sandbox>, x: i64, z: i64) -> (i64, BlockId) {
        (0..320)
            .rev()
            .map(|y| (y, r.world().block(WorldPos::new(x, y, z))))
            .find(|&(_, block)| block != BlockId::AIR)
            .unwrap_or_else(|| panic!("nothing at {x}, {z}"))
    }

    /// Every world declares the five biomes, over blocks of this game, with the
    /// values of the plan's table and snow on the mountains alone.
    #[test]
    fn the_game_declares_five_biomes() {
        for world in WorldKind::ALL {
            let mut setup = Setup::new(TickRate::DEFAULT);
            let mut game = Sandbox::new(world);
            game.init(&mut setup).unwrap();
            let blocks = game.blocks.unwrap();
            let biomes = setup.into_declarations().biomes;
            let table: Vec<_> = biomes
                .iter()
                .map(|biome| {
                    let land = biome.land;
                    (
                        biome.name.as_str(),
                        (biome.climate.temperature, biome.climate.humidity),
                        (land.base_height, land.amplitude, land.wavelength),
                        (land.octaves, land.roughness, land.soil_depth),
                        [land.surface, land.soil, land.rock],
                        biome.high.map(|h| (h.from, h.surface, h.soil)),
                    )
                })
                .collect();
            let Blocks {
                grass,
                dirt,
                stone,
                sand,
                sandstone,
                snow,
                frost,
                ..
            } = blocks;
            assert_eq!(
                table,
                [
                    (
                        "sandbox:plains",
                        (0.55, 0.60),
                        (68.0, 10.0, 220.0),
                        (4, 0.45, 3),
                        [grass, dirt, stone],
                        None
                    ),
                    (
                        "sandbox:desert",
                        (0.85, 0.20),
                        (72.0, 16.0, 140.0),
                        (3, 0.40, 3),
                        [sand, sandstone, stone],
                        None
                    ),
                    (
                        "sandbox:mountains",
                        (0.35, 0.35),
                        (150.0, 130.0, 420.0),
                        (6, 0.50, 3),
                        [stone, stone, stone],
                        Some((170.0, snow, snow))
                    ),
                    (
                        "sandbox:tundra",
                        (0.12, 0.60),
                        (70.0, 14.0, 260.0),
                        (4, 0.45, 3),
                        [frost, dirt, stone],
                        None
                    ),
                    (
                        "sandbox:forest",
                        (0.50, 0.82),
                        (74.0, 18.0, 200.0),
                        (4, 0.45, 3),
                        [grass, dirt, stone],
                        None
                    ),
                ],
                "{world:?}"
            );
            // Each has a map color of its own.
            for (i, biome) in biomes.iter().enumerate() {
                assert!(biomes[i + 1..].iter().all(|o| o.color != biome.color));
            }
        }
    }

    /// With the default sliders, each biome is found by its surface within
    /// 4 km of the start, the mountains by their snow. The plains under the
    /// start and the desert are both within the start's view distance.
    #[test]
    fn the_four_biomes_are_found_near_the_start() {
        let start = terrain::BIOMES_START.position;
        let places: [(i64, i64, Surface); 4] = [
            (600, 500, |b| b.grass),
            (628, 256, |b| b.sand),
            (224, -292, |b| b.frost),
            (1096, 284, |b| b.snow),
        ];
        for (x, z, want) in places {
            assert!(Vec2::new(x as f32 - start.x, z as f32 - start.z).length() < 4000.0);
            // Over the place, at a height from which 5 chunks reach all the
            // ground.
            let r = loaded(Some(&format!("{x},140,{z},0,0")), "4");
            let blocks = r.simulation().game().blocks.unwrap();
            assert_eq!(top(&r, x, z).1, want(blocks), "at {x}, {z}");
        }
        // Two biomes in view from the start: its view distance is 384 blocks.
        assert!(Vec2::new(628.0 - start.x, 256.0 - start.z).length() < 384.0);
    }

    /// The camera starts above the highest ground there can be, flying.
    #[test]
    fn the_camera_of_the_biomes_starts_above_the_highest_ground() {
        let mut r = Runner::new(Sandbox::new(WorldKind::Biomes), TickRate::DEFAULT).unwrap();
        let camera = camera_of(&r, 0.0, Vec2::ZERO);
        assert_eq!(camera.position, terrain::BIOMES_START.position);
        let mut setup = Setup::new(TickRate::DEFAULT);
        Sandbox::new(WorldKind::Biomes).init(&mut setup).unwrap();
        for biome in setup.into_declarations().biomes {
            assert!(camera.position.y > biome.land.base_height + biome.land.amplitude);
        }
        assert!(camera.forward().y < 0.0);
        r.step();
        assert_eq!(r.simulation().game().mode, Mode::Flying);
    }

    /// The window's player is put on the ground under the start, on the
    /// highest block of the columns it covers, and stands.
    #[test]
    fn the_player_lands_in_the_biomes() {
        let asked = options(WorldKind::Biomes, Opening::Window).with("view_distance", "8");
        let mut r = Runner::new(create(&asked), TickRate::DEFAULT).unwrap();
        r.step();
        assert_eq!(r.simulation().game().mode, Mode::Landing);
        r.finish_loading();
        r.step();
        let game = r.simulation().game();
        assert_eq!(game.mode, Mode::Walking);
        let body = game.body.unwrap();
        let start = terrain::BIOMES_START.position;
        assert_eq!((body.position.x, body.position.z), (start.x, start.z));
        let highest = [(599, 499), (599, 500), (600, 499), (600, 500)]
            .into_iter()
            .map(|(x, z)| top(&r, x, z).0)
            .max()
            .unwrap();
        assert_eq!(body.position.y.to_bits(), ((highest + 1) as f32).to_bits());
        r.step();
        assert!(r.simulation().game().body.unwrap().on_ground);
    }
}
