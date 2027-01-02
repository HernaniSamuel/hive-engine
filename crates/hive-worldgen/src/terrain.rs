//! The stage `hive:terrain`: a heightmap of one height per column, from
//! [`Fractal`] noise, filled with a surface block over soil over rock.

use std::sync::Arc;

use hive_noise::Fractal;
use hive_world::{BlockId, CHUNK_SIZE, ChunkBlocks, LocalPos};

use crate::columns::ColumnSpot;
use crate::generator::take;
use crate::land::{Bounds, Survey};
use crate::stage::{Stage, StageContext, StageError};

/// The settings of the terrain stage: hills of one height per column.
///
/// The height of the column at `(x, z)` is
/// `floor(base_height + amplitude * noise)`, with the noise in -1..=1, so it
/// stays within `amplitude` of `base_height`, rounded down. The block at that
/// height is `surface`, the `soil_depth` blocks under it are `soil`, and every
/// block below is `rock`, without end. Above it the stage writes nothing.
///
/// A setting outside its range is clamped to it, and a NaN becomes the
/// minimum ([`WorldGenDef::clamped`](crate::WorldGenDef::clamped)).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerrainDef {
    /// The height the hills rise from and fall below, in blocks,
    /// -65 536..=65 536.
    pub base_height: f32,
    /// How far a height can be from `base_height`, in blocks, 0..=4096.
    pub amplitude: f32,
    /// The width of the largest hills, in blocks, 1..=65 536: the wavelength
    /// of the first octave of the noise.
    pub wavelength: f32,
    /// Layers of noise, 1..=8, each with half the wavelength of the last.
    pub octaves: u8,
    /// Each octave's strength over the last's, 0..=1: how much fine detail.
    pub roughness: f32,
    /// Blocks of `soil` under the surface, 0..=32.
    pub soil_depth: u8,
    /// The top block of each column.
    pub surface: BlockId,
    /// The blocks just under the surface.
    pub soil: BlockId,
    /// Everything deeper.
    pub rock: BlockId,
}

/// `v` brought into `min..=max`, a NaN becoming `min`.
pub(crate) fn clamp(v: f32, min: f32, max: f32) -> f32 {
    // `f32::clamp` would keep a NaN.
    if v.is_nan() { min } else { v.clamp(min, max) }
}

impl TerrainDef {
    /// The height, before it is floored to a block, where the noise is
    /// `value`. It never decreases as `value` grows, so the heights at -1 and
    /// 1 bound every column's.
    pub(crate) fn height_at(&self, value: f64) -> f64 {
        f64::from(self.base_height) + f64::from(self.amplitude) * value
    }

    /// Appends the settings to `out`, as
    /// [`WorldGenDef::encode`](crate::WorldGenDef::encode) does.
    pub(crate) fn encode(&self, out: &mut Vec<u8>) {
        // Taken apart whole, so that a new setting does not compile until it
        // is encoded.
        let Self {
            base_height,
            amplitude,
            wavelength,
            octaves,
            roughness,
            soil_depth,
            surface,
            soil,
            rock,
        } = *self;
        for number in [base_height, amplitude, wavelength, roughness] {
            out.extend_from_slice(&number.to_le_bytes());
        }
        out.extend_from_slice(&[octaves, soil_depth]);
        for block in [surface, soil, rock] {
            out.extend_from_slice(&block.to_bits().to_le_bytes());
        }
    }

    /// The settings [`encode`](Self::encode) wrote at the start of `bytes`,
    /// which moves past them.
    ///
    /// # Panics
    ///
    /// May panic on bytes that `encode` did not write.
    pub(crate) fn decode(bytes: &mut &[u8]) -> Self {
        // The fields are read in the order `encode` writes them.
        let [base_height, amplitude, wavelength, roughness] =
            std::array::from_fn(|_| f32::from_le_bytes(take(bytes)));
        let [octaves, soil_depth] = take(bytes);
        let [surface, soil, rock] =
            std::array::from_fn(|_| BlockId::from_bits(u16::from_le_bytes(take(bytes))));
        Self {
            base_height,
            amplitude,
            wavelength,
            octaves,
            roughness,
            soil_depth,
            surface,
            soil,
            rock,
        }
    }

    /// The settings brought into their ranges.
    pub(crate) fn clamped(self) -> Self {
        Self {
            base_height: clamp(self.base_height, -65_536.0, 65_536.0),
            amplitude: clamp(self.amplitude, 0.0, 4096.0),
            wavelength: clamp(self.wavelength, 1.0, 65_536.0),
            octaves: self.octaves.clamp(1, 8),
            roughness: clamp(self.roughness, 0.0, 1.0),
            soil_depth: self.soil_depth.min(32),
            ..self
        }
    }
}

/// The hills of one world: their settings and their noise.
pub(crate) struct Hills {
    /// Clamped.
    def: TerrainDef,
    noise: Fractal,
}

impl Hills {
    /// The hills of the world in which the terrain stage has the seed
    /// `stage_seed`.
    pub(crate) fn new(stage_seed: u64, def: TerrainDef) -> Self {
        let def = def.clamped();
        Self {
            noise: Fractal::new(
                stage_seed,
                f64::from(def.wavelength),
                def.octaves,
                f64::from(def.roughness),
            ),
            def,
        }
    }

    /// The top block of a column.
    pub(crate) fn top(&self, spot: ColumnSpot) -> BlockId {
        spot.top.unwrap_or(self.def.surface)
    }

    /// The height of a block where the noise is `value`.
    fn height_at(&self, value: f64) -> i64 {
        self.def.height_at(value).floor() as i64
    }

    /// The lowest and the highest any column can be.
    pub(crate) fn bounds(&self) -> (i64, i64) {
        (self.height_at(-1.0), self.height_at(1.0))
    }

    /// The height of the block column `(x, z)`.
    fn height(&self, x: i64, z: i64) -> i64 {
        // Exact up to 2^53 blocks; beyond that neighbouring columns round to
        // one `f64` and the terrain loses detail, the same way on every
        // platform (ADR 0024).
        self.height_at(self.noise.sample(x as f64, z as f64))
    }

    /// The block column `(x, z)` as a [`Column`](crate::columns::Column) keeps
    /// it: no biome, no beach.
    pub(crate) fn kept(&self, x: i64, z: i64) -> ColumnSpot {
        ColumnSpot {
            // Within 65 536 + 4096 of zero, once clamped.
            height: i32::try_from(self.height(x, z)).expect("a clamped height"),
            biome: 0,
            beach: false,
            top: None,
        }
    }
}

/// The terrain stage.
pub(crate) struct Terrain {
    /// Seeded with this stage's seed.
    hills: Arc<Hills>,
    /// Of `survey`.
    bounds: Bounds,
    /// Their ground, which keeps the columns worked out so far.
    survey: Arc<Survey>,
}

impl Terrain {
    /// The stage's name, which its seed comes from.
    pub(crate) const NAME: &'static str = "hive:terrain";

    /// `survey` is that of `hills`.
    pub(crate) fn new(hills: Arc<Hills>, survey: Arc<Survey>) -> Self {
        Self {
            hills,
            bounds: survey.bounds(),
            survey,
        }
    }
}

impl Stage for Terrain {
    // The trait ties the name to `self`; other stages may build theirs.
    #[allow(clippy::unnecessary_literal_bound)]
    fn name(&self) -> &str {
        Self::NAME
    }

    fn run(&self, context: &StageContext<'_>, blocks: &mut ChunkBlocks) -> Result<(), StageError> {
        let position = context.position();
        let bottom = position.origin().y;
        // Not `bottom + 32 - 1`, which overflows in the last chunk of the world.
        let top = bottom + i64::from(CHUNK_SIZE - 1);
        let def = &self.hills.def;
        let depth = i64::from(def.soil_depth);
        let Bounds {
            lowest, highest, ..
        } = self.bounds;
        // A chunk wholly above or below every column needs no noise.
        if bottom > highest {
            return Ok(());
        }
        if top < lowest - depth {
            blocks.fill(def.rock);
            return Ok(());
        }
        let own = [position.x(), position.z()];
        let column = self.survey.column(own, || context.shape())?;
        // The same two shortcuts, with the bounds of this column's heights.
        if bottom > i64::from(column.high()) {
            return Ok(());
        }
        if top < i64::from(column.low()) - depth {
            blocks.fill(def.rock);
            return Ok(());
        }
        let side = CHUNK_SIZE as u8;
        for z in 0..side {
            for x in 0..side {
                let spot = column.spot(x, z);
                let height = i64::from(spot.height);
                for y in 0..side {
                    let block_y = bottom + i64::from(y);
                    if block_y > height {
                        break;
                    }
                    let id = if block_y == height {
                        self.hills.top(spot)
                    } else if block_y >= height - depth {
                        def.soil
                    } else {
                        def.rock
                    };
                    let local = LocalPos::new(x, y, z).expect("below the chunk's side");
                    blocks.set(local, id);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use hive_noise::named_seed;
    use hive_world::{BlockProperties, ChunkPos, RegistryBuilder, WorldPos};

    use super::*;
    use crate::generator::{Generator, Land, WorldGenDef};

    /// Surface, soil, rock and a block no terrain uses.
    fn blocks() -> [BlockId; 4] {
        let mut registry = RegistryBuilder::new();
        ["test:grass", "test:dirt", "test:stone", "test:marker"].map(|name| {
            let properties = BlockProperties {
                color: [0.5; 3],
                opaque: true,
                textures: None,
            };
            registry.register(name, properties).expect("a new name")
        })
    }

    fn def(base_height: f32, amplitude: f32) -> TerrainDef {
        let [surface, soil, rock, _] = blocks();
        TerrainDef {
            base_height,
            amplitude,
            wavelength: 128.0,
            octaves: 3,
            roughness: 0.5,
            soil_depth: 3,
            surface,
            soil,
            rock,
        }
    }

    const SEED: u64 = 7;

    fn generator(terrain: TerrainDef) -> Generator {
        Generator::new(&WorldGenDef {
            seed: SEED,
            land: Land::Hills(terrain),
        })
    }

    fn pos(x: i64, y: i64, z: i64) -> ChunkPos {
        ChunkPos::new(x, y, z).expect("in range")
    }

    fn generate(generator: &Generator, at: ChunkPos) -> ChunkBlocks {
        let mut out = ChunkBlocks::new();
        generator.generate(at, &mut out).expect("no stage fails");
        out
    }

    /// The chunk computed one block at a time, with no shortcut.
    fn block_by_block(def: TerrainDef, at: ChunkPos) -> ChunkBlocks {
        let hills = Hills::new(named_seed(SEED, "hive:terrain"), def);
        let mut out = ChunkBlocks::new();
        for (local, _) in ChunkBlocks::new().blocks() {
            let block: WorldPos = at.block(local);
            let height = hills.height(block.x, block.z);
            // Saturating: the difference passes `i64` at the ends of the world.
            let below = height.saturating_sub(block.y);
            let id = match below {
                ..0 => BlockId::AIR,
                0 => def.surface,
                _ if below <= i64::from(def.soil_depth) => def.soil,
                _ => def.rock,
            };
            out.set(local, id);
        }
        out
    }

    /// The column at local `(x, z)` of four chunks stacked at `(cx, cz)`,
    /// bottom up.
    fn column(generator: &Generator, cx: i64, cz: i64, x: u8, z: u8) -> Vec<BlockId> {
        (-2..=1)
            .flat_map(|cy| {
                let chunk = generate(generator, pos(cx, cy, cz));
                (0..32).map(move |y| chunk.get(LocalPos::new(x, y, z).expect("local")))
            })
            .collect()
    }

    #[test]
    fn a_deep_and_a_sky_chunk_come_out_compact() {
        let terrain = def(0.0, 20.0);
        let generator = generator(terrain);
        let [surface, ..] = blocks();
        let mut registry = RegistryBuilder::new();
        for name in ["test:grass", "test:dirt", "test:stone"] {
            let properties = BlockProperties {
                color: [0.5; 3],
                opaque: true,
                textures: None,
            };
            registry.register(name, properties).expect("a new name");
        }
        let mut world = hive_world::World::new(registry.build());
        let compact = |out: &ChunkBlocks| format!("{out:?}").contains("compact: true");

        // One buffer, as a caller that reuses it: a mixed chunk before each.
        let mut out = generate(&generator, pos(0, -1, 0));
        assert!(!compact(&out), "{out:?}");
        assert!(out.blocks().any(|(_, id)| id == surface));

        let deep = pos(0, -3, 0);
        generator.generate(deep, &mut out).expect("no stage fails");
        assert!(compact(&out), "{out:?}");
        world.replace_chunk(deep, &out).expect("known ids");
        let rock = world.chunk(deep).expect("not air").uniform();
        assert_eq!(rock, Some(terrain.rock));

        for cy in [-1, 3] {
            generator
                .generate(pos(0, cy, 0), &mut out)
                .expect("no stage fails");
        }
        assert!(compact(&out), "{out:?}");
        assert!(out.blocks().all(|(_, id)| id == BlockId::AIR));
    }

    #[test]
    fn a_column_is_surface_over_soil_over_rock_under_air() {
        for soil_depth in [0, 1, 3, 32] {
            let def = TerrainDef {
                soil_depth,
                ..def(0.0, 20.0)
            };
            let generator = generator(def);
            for (x, z) in [(0, 0), (5, 31), (31, 7), (16, 16)] {
                let ids = column(&generator, -1, 0, x, z);
                let solid = ids.iter().take_while(|&&id| id != BlockId::AIR).count();
                assert!(ids[solid..].iter().all(|&id| id == BlockId::AIR));
                let depth = usize::from(soil_depth);
                assert_eq!(ids[solid - 1], def.surface);
                assert!(
                    ids[solid - 1 - depth..solid - 1]
                        .iter()
                        .all(|&id| id == def.soil)
                );
                assert!(ids[..solid - 1 - depth].iter().all(|&id| id == def.rock));
            }
        }
    }

    #[test]
    fn heights_continue_across_chunk_borders_on_every_side() {
        let def = def(0.0, 20.0);
        let generator = generator(def);
        // 4 by 4 chunks around the origin, one row of heights per block of x.
        let mut heights = vec![vec![0_i64; 128]; 128];
        for cx in -2..2 {
            for cz in -2..2 {
                let chunks: Vec<_> = (-2..=1)
                    .map(|cy| generate(&generator, pos(cx, cy, cz)))
                    .collect();
                for x in 0..32_u8 {
                    for z in 0..32_u8 {
                        let tops: Vec<i64> = (-64..64_i64)
                            .zip(chunks.iter().flat_map(|chunk| {
                                (0..32)
                                    .map(move |y| chunk.get(LocalPos::new(x, y, z).expect("local")))
                            }))
                            .filter(|&(_, id)| id == def.surface)
                            .map(|(y, _)| y)
                            .collect();
                        // One surface in the whole stack: the layers go on
                        // across the borders above and below.
                        assert_eq!(tops.len(), 1, "{cx} {cz} {x} {z}");
                        let at = |c: i64, l: u8| ((c + 2) * 32) as usize + usize::from(l);
                        heights[at(cx, x)][at(cz, z)] = tops[0];
                    }
                }
            }
        }
        // These settings rise less than a block per block, so a step of more
        // than one between neighbours would be a seam.
        for x in 0..128 {
            for z in 0..128 {
                if x > 0 {
                    assert!((heights[x][z] - heights[x - 1][z]).abs() <= 1, "{x} {z}");
                }
                if z > 0 {
                    assert!((heights[x][z] - heights[x][z - 1]).abs() <= 1, "{x} {z}");
                }
            }
        }
        // Not flat, or the test would prove nothing.
        let all: Vec<_> = heights.iter().flatten().collect();
        assert!(all.iter().max() > all.iter().min());
    }

    #[test]
    fn every_height_is_within_the_amplitude_of_the_base() {
        for (base, amplitude, low, high) in [
            (0.0, 20.0, -20, 20),
            (10.5, 3.25, 7, 13),
            (-100.0, 4096.0, -4196, 3996),
        ] {
            let def = TerrainDef {
                octaves: 8,
                roughness: 1.0,
                wavelength: 16.0,
                ..def(base, amplitude)
            };
            let hills = Hills::new(99, def);
            for x in -200..200 {
                for z in -200..200 {
                    let height = hills.height(x, z);
                    assert!((low..=high).contains(&height), "{height} at {x} {z}");
                }
            }
        }
    }

    #[test]
    fn the_noise_has_the_settings_of_the_definition() {
        // None of them the value of the other tests.
        let narrow = TerrainDef {
            wavelength: 64.0,
            octaves: 5,
            roughness: 0.75,
            ..def(0.0, 20.0)
        };
        let wide = TerrainDef {
            wavelength: 256.0,
            ..narrow
        };
        let (narrow, wide) = (Hills::new(99, narrow), Hills::new(99, wide));
        let expected = Fractal::new(99, 64.0, 5, 0.75);
        let mut heights = Vec::new();
        for x in -40..40 {
            for z in -40..40 {
                // Four times the wavelength gives hills four times as wide.
                let height = narrow.height(x, z);
                assert_eq!(wide.height(4 * x, 4 * z), height, "{x} {z}");
                heights.push(height);
                let (x, z) = (x as f64, z as f64);
                assert_eq!(
                    narrow.noise.sample(x, z).to_bits(),
                    expected.sample(x, z).to_bits()
                );
            }
        }
        // Not flat, or the widths would prove nothing.
        assert!(heights.iter().max() > heights.iter().min());
    }

    #[test]
    fn the_shortcuts_give_the_blocks_computed_one_by_one() {
        // Bases that put the bounds on, and one block either side of, the
        // borders between chunks, with and without hills.
        for amplitude in [0.0, 8.0] {
            for base in -2..=2_i8 {
                for edge in [-40.0, -32.0, 0.0, 32.0, 35.0, 40.0] {
                    let def = def(edge + f32::from(base) - 1.0, amplitude);
                    let generator = generator(def);
                    for cy in -3..=2 {
                        let at = pos(1, cy, -2);
                        assert!(
                            generate(&generator, at) == block_by_block(def, at),
                            "base {} amplitude {amplitude} chunk {cy}",
                            def.base_height
                        );
                    }
                }
            }
        }
    }

    /// Hills much taller than any one chunk column spans, so that a column's
    /// own bounds are far inside those of the whole terrain.
    fn tall(base_height: f32) -> TerrainDef {
        TerrainDef {
            wavelength: 512.0,
            ..def(base_height, 200.0)
        }
    }

    /// The lowest and highest height of the chunk column at `(cx, cz)`.
    fn bounds(terrain: TerrainDef, cx: i64, cz: i64) -> (i64, i64) {
        let generator = generator(terrain);
        generate(&generator, pos(cx, 0, cz));
        let column = generator
            .columns()
            .get_or_make([cx, cz], || panic!("chunk 0 needs the column"))
            .expect("kept");
        (i64::from(column.low()), i64::from(column.high()))
    }

    #[test]
    fn a_column_s_own_shortcuts_give_the_blocks_computed_one_by_one() {
        let (cx, cz) = (3, -5);
        let depth = i64::from(tall(0.0).soil_depth);
        let (low, high) = bounds(tall(0.0), cx, cz);
        // The column spans a fraction of the 400 blocks of the terrain.
        assert!(high - low < 64, "{low} {high}");
        // Puts the column's highest block, and the lowest of its soil, on and
        // one block either side of a border between chunks: 0 and 32.
        for edge in [high, low - depth] {
            for target in [-1, 0, 1, 31, 32, 33] {
                let def = tall((target - edge) as f32);
                let moved = bounds(def, cx, cz);
                assert_eq!(moved, (low + target - edge, high + target - edge));
                let generator = generator(def);
                for cy in -4..=4 {
                    let at = pos(cx, cy, cz);
                    assert!(
                        generate(&generator, at) == block_by_block(def, at),
                        "base {} chunk {cy}",
                        def.base_height
                    );
                }
            }
        }
    }

    /// The chunks of two columns, several chunks tall, whose blocks the
    /// columns' heights decide.
    fn stacked() -> Vec<ChunkPos> {
        [(0, 0), (-1, 7)]
            .into_iter()
            .flat_map(|(cx, cz)| (-8..=8).map(move |cy| pos(cx, cy, cz)))
            .collect()
    }

    #[test]
    fn the_order_and_the_generator_do_not_change_a_column_s_chunks() {
        let def = tall(10.0);
        let chunks = stacked();
        // Each from a generator that has made nothing.
        let alone: Vec<_> = chunks
            .iter()
            .map(|&at| generate(&generator(def), at))
            .collect();
        assert!(
            alone
                .iter()
                .any(|c| c.blocks().any(|(_, id)| id == def.soil))
        );

        let shared = generator(def);
        for (at, expected) in chunks.iter().zip(&alone) {
            assert!(generate(&shared, *at) == *expected, "{at:?} upwards");
        }
        assert_eq!(shared.columns().len(), 2);
        let other = generator(def);
        for (at, expected) in chunks.iter().zip(&alone).rev() {
            assert!(generate(&other, *at) == *expected, "{at:?} downwards");
        }
        // Again, with the columns thrown away between chunks.
        for (at, expected) in chunks.iter().zip(&alone) {
            other.forget_columns();
            assert!(generate(&other, *at) == *expected, "{at:?} forgotten");
        }
    }

    #[test]
    fn threads_share_a_generator() {
        let def = tall(10.0);
        let chunks = stacked();
        let expected: Vec<_> = chunks
            .iter()
            .map(|&at| generate(&generator(def), at))
            .collect();
        let shared = generator(def);
        std::thread::scope(|scope| {
            for thread in 0..4 {
                let (shared, chunks, expected) = (&shared, &chunks, &expected);
                scope.spawn(move || {
                    // Each starts at its own chunk, so that they meet at both
                    // columns while they are being made.
                    for i in 0..chunks.len() {
                        let i = (i + thread * 9) % chunks.len();
                        assert!(generate(shared, chunks[i]) == expected[i], "{i}");
                    }
                });
            }
        });
        assert_eq!(shared.columns().len(), 2);
    }

    #[test]
    fn a_column_evicted_from_a_generator_comes_back_equal() {
        let def = tall(10.0);
        let generator = generator(def);
        let at = pos(0, 0, 0);
        let first = generate(&generator, at);
        for cx in 1..=1100 {
            generate(&generator, pos(cx, 0, 0));
        }
        assert_eq!(generator.kept_columns(), 1024);
        assert!(generate(&generator, at) == first);
        assert_eq!(generator.kept_columns(), 1024);
    }

    #[test]
    fn ground_is_the_top_block_of_the_generated_hills() {
        // Tall enough that a wrong seed would give other heights.
        let def = tall(10.0);
        let generator = generator(def);
        for (cx, cz) in [(0, 0), (-1, -1), (-40, 7), (5, -23)] {
            let chunks: Vec<_> = (-7..=7)
                .map(|cy| generate(&generator, pos(cx, cy, cz)))
                .collect();
            for x in 0..32_u8 {
                for z in 0..32_u8 {
                    let (world_x, world_z) = (cx * 32 + i64::from(x), cz * 32 + i64::from(z));
                    let top = (-7 * 32..8 * 32_i64)
                        .zip(chunks.iter().flat_map(|chunk| {
                            (0..32).map(move |y| chunk.get(LocalPos::new(x, y, z).expect("local")))
                        }))
                        .filter(|&(_, id)| id != BlockId::AIR)
                        .last()
                        .expect("ground");
                    let ground = generator.ground(world_x, world_z).expect("hills");
                    assert_eq!(ground.biome, None);
                    assert_eq!(top, (ground.height, def.surface), "{world_x} {world_z}");
                    assert_eq!(ground.surface, def.surface);
                }
            }
        }
    }

    #[test]
    fn amplitude_zero_is_flat() {
        let def = def(5.5, 0.0);
        let generator = generator(def);
        for at in [pos(0, 0, 0), pos(-7, 0, 100)] {
            for (local, id) in generate(&generator, at).blocks() {
                let expected = match local.y() {
                    0..=1 => def.rock,
                    2..=4 => def.soil,
                    5 => def.surface,
                    _ => BlockId::AIR,
                };
                assert_eq!(id, expected, "{local:?}");
            }
        }
    }

    #[test]
    fn the_extreme_chunk_positions_do_not_overflow() {
        // The second takes the noise's cells past `i64`, where they saturate.
        let finest = TerrainDef {
            wavelength: 1.0,
            octaves: 8,
            ..def(0.0, 20.0)
        };
        for def in [def(0.0, 20.0), finest] {
            let generator = generator(def);
            let (min, max) = (ChunkPos::MIN, ChunkPos::MAX);
            for x in [min, max] {
                for z in [min, max] {
                    for y in [min, 0, max] {
                        let at = pos(x, y, z);
                        assert!(
                            generate(&generator, at) == block_by_block(def, at),
                            "{at:?}"
                        );
                    }
                }
            }
        }
    }

    /// Wraps the terrain stage and keeps the seed it was given.
    struct SeedLog {
        terrain: Terrain,
        seeds: Arc<Mutex<Vec<u64>>>,
    }

    impl Stage for SeedLog {
        fn name(&self) -> &str {
            self.terrain.name()
        }

        fn run(
            &self,
            context: &StageContext<'_>,
            blocks: &mut ChunkBlocks,
        ) -> Result<(), StageError> {
            self.seeds.lock().unwrap().push(context.stage_seed());
            self.terrain.run(context, blocks)
        }
    }

    /// Writes one block high up in the chunk.
    struct Marker(BlockId);

    impl Stage for Marker {
        // As in `Terrain`: the trait ties the name to `self`.
        #[allow(clippy::unnecessary_literal_bound)]
        fn name(&self) -> &str {
            "test:marker"
        }

        fn run(&self, _: &StageContext<'_>, blocks: &mut ChunkBlocks) -> Result<(), StageError> {
            blocks.set(LocalPos::new(1, 31, 1).expect("local"), self.0);
            Ok(())
        }
    }

    /// Writes nothing.
    struct Idle;

    impl Stage for Idle {
        // As in `Terrain`: the trait ties the name to `self`.
        #[allow(clippy::unnecessary_literal_bound)]
        fn name(&self) -> &str {
            "test:idle"
        }

        fn run(&self, _: &StageContext<'_>, _: &mut ChunkBlocks) -> Result<(), StageError> {
            Ok(())
        }
    }

    #[test]
    fn another_stage_before_or_after_changes_nothing_in_the_terrain() {
        let [.., marker] = blocks();
        let def = def(0.0, 20.0);
        let at = pos(0, 0, 0);
        let alone = generate(&generator(def), at);

        let seeds = Arc::default();
        let terrain = || -> Box<dyn Stage> {
            let hills = Arc::new(Hills::new(named_seed(SEED, Terrain::NAME), def));
            let survey = Survey::of_hills(Arc::clone(&hills), 0);
            Box::new(SeedLog {
                terrain: Terrain::new(hills, survey),
                seeds: Arc::clone(&seeds),
            })
        };
        let lists: [Vec<Box<dyn Stage>>; 3] = [
            vec![terrain()],
            vec![Box::new(Idle), terrain()],
            vec![terrain(), Box::new(Idle)],
        ];
        for stages in lists {
            assert!(generate(&Generator::with_stages(SEED, stages), at) == alone);
        }
        // A copy, so the lock is free for the run below.
        let seen = seeds.lock().unwrap().clone();
        assert_eq!(seen, [named_seed(SEED, "hive:terrain"); 3]);

        // Above the ground the terrain leaves what an earlier stage wrote.
        let stages: Vec<Box<dyn Stage>> = vec![Box::new(Marker(marker)), terrain()];
        let mut with_marker = generate(&Generator::with_stages(SEED, stages), at);
        let high = LocalPos::new(1, 31, 1).expect("local");
        assert_eq!(with_marker.get(high), marker);
        with_marker.set(high, BlockId::AIR);
        assert!(with_marker == alone);
    }

    #[test]
    fn settings_out_of_range_are_clamped() {
        let base = def(0.0, 0.0);
        let low = TerrainDef {
            base_height: f32::NEG_INFINITY,
            amplitude: -1.0,
            wavelength: 0.0,
            octaves: 0,
            roughness: -0.5,
            soil_depth: 0,
            ..base
        };
        let minimum = TerrainDef {
            base_height: -65_536.0,
            amplitude: 0.0,
            wavelength: 1.0,
            octaves: 1,
            roughness: 0.0,
            soil_depth: 0,
            ..base
        };
        let high = TerrainDef {
            base_height: f32::INFINITY,
            amplitude: 1e9,
            wavelength: f32::INFINITY,
            octaves: u8::MAX,
            roughness: 2.0,
            soil_depth: u8::MAX,
            ..base
        };
        let maximum = TerrainDef {
            base_height: 65_536.0,
            amplitude: 4096.0,
            wavelength: 65_536.0,
            octaves: 8,
            roughness: 1.0,
            soil_depth: 32,
            ..base
        };
        let nan = TerrainDef {
            base_height: f32::NAN,
            amplitude: f32::NAN,
            wavelength: f32::NAN,
            roughness: f32::NAN,
            ..low
        };
        assert_eq!(low.clamped(), minimum);
        assert_eq!(high.clamped(), maximum);
        assert_eq!(nan.clamped(), minimum);
        assert_eq!(base.clamped(), base);

        // The public way in: the world's seed is kept, the terrain clamped.
        let def = WorldGenDef {
            seed: u64::MAX,
            land: Land::Hills(high),
        };
        assert_eq!(def.clone().clamped().seed, u64::MAX);
        assert_eq!(def.clamped().land, Land::Hills(maximum));
        // And `Generator::new` applies it.
        for cy in [-1, 0, 2000] {
            let at = pos(0, cy, 0);
            assert!(generate(&generator(high), at) == generate(&generator(maximum), at));
        }
    }
}
