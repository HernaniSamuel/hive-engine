//! The ordered stages that make a chunk (ADR 0019), and the definition a game
//! gives to get the engine's own (ADR 0025).

use std::sync::Arc;

use hive_world::{BlockId, ChunkBlocks, ChunkPos, is_valid_name};

use crate::biomes::{BiomeField, BiomeLayout, BiomeStage, Biomes};
use crate::columns::Columns;
use crate::noise::Fractal;
use crate::sea::Sea;
use crate::seed;
use crate::stage::{Stage, StageContext};
use crate::terrain::{Terrain, TerrainDef};
use crate::trees::{TreeStage, TreeStores, Trees};

/// What a game says about the world to generate: the seed and the land, as
/// plain data (ADR 0025).
#[derive(Debug, Clone, PartialEq)]
pub struct WorldGenDef {
    /// The world's seed: every stage's seeds come from it.
    pub seed: u64,
    /// What the land is made of.
    pub land: Land,
}

/// What the land of a world is made of (ADR 0049), which picks the engine's
/// stage.
#[derive(Debug, Clone, PartialEq)]
pub enum Land {
    /// The hills of the stage `hive:terrain`.
    Hills(TerrainDef),
    /// The biomes of the stage `hive:biomes`, and the trees of the stage
    /// `hive:trees` on them.
    Biomes {
        /// The size of the climate's zones and the width of the blend.
        layout: BiomeLayout,
        /// Every biome of the world.
        biomes: Biomes,
        /// Every kind of tree of the world; may be empty. Built with
        /// `biomes`, whose names they grow in.
        trees: Trees,
    },
}

/// The bytes that say which [`Land`] follows.
const HILLS: u8 = 0;
const BIOMES: u8 = 1;

impl WorldGenDef {
    /// This definition with every setting brought into its range, a NaN
    /// becoming the minimum ([`Biomes`] and [`Trees`] are so from the start).
    /// A factor of 0 on the trees ([`BiomeLayout::trees`]) empties their list,
    /// and an empty list sets the factor to 0, so that all lands without trees
    /// are one. Two definitions that clamp to the same one generate the same
    /// world.
    #[must_use]
    pub fn clamped(self) -> Self {
        let land = match self.land {
            Land::Hills(terrain) => Land::Hills(terrain.clamped()),
            Land::Biomes {
                layout,
                biomes,
                trees,
            } => {
                let mut layout = layout.clamped();
                let trees = if layout.trees == 0.0 {
                    Trees::default()
                } else {
                    trees
                };
                if trees.is_empty() {
                    layout.trees = 0.0;
                }
                Land::Biomes {
                    layout,
                    biomes,
                    trees,
                }
            }
        };
        Self { land, ..self }
    }

    /// Appends the definition to `out` as bytes, to send to another copy of
    /// the program (ADR 0043). The blocks are bare numbers
    /// ([`BlockId::to_bits`]), so the bytes are no format: never store them.
    pub fn encode(&self, out: &mut Vec<u8>) {
        let Self { seed, land } = self;
        out.extend_from_slice(&seed.to_le_bytes());
        match land {
            Land::Hills(terrain) => {
                out.push(HILLS);
                terrain.encode(out);
            }
            Land::Biomes {
                layout,
                biomes,
                trees,
            } => {
                // Taken apart whole, so that a new setting does not compile
                // until it is encoded.
                let BiomeLayout {
                    size,
                    blend,
                    trees: factor,
                    sea,
                } = *layout;
                out.push(BIOMES);
                for number in [size, blend, factor] {
                    out.extend_from_slice(&number.to_le_bytes());
                }
                out.push(u8::from(sea.is_some()));
                if let Some(sea) = sea {
                    sea.encode(out);
                }
                biomes.encode(out);
                trees.encode(out);
            }
        }
    }

    /// The definition that [`encode`](Self::encode) wrote at the start of
    /// `bytes`, bit for bit; `bytes` moves past it.
    ///
    /// # Panics
    ///
    /// May panic on bytes that `encode` did not write.
    pub fn decode(bytes: &mut &[u8]) -> Self {
        // The fields are read in the order `encode` writes them.
        let seed = u64::from_le_bytes(take(bytes));
        let land = match take(bytes) {
            [HILLS] => Land::Hills(TerrainDef::decode(bytes)),
            [BIOMES] => {
                let [size, blend, factor] =
                    std::array::from_fn(|_| f32::from_le_bytes(take(bytes)));
                let [has_sea] = take(bytes);
                let sea = (has_sea != 0).then(|| Sea::decode(bytes));
                let biomes = Biomes::decode(bytes);
                let trees = Trees::decode(bytes, &biomes);
                Land::Biomes {
                    layout: BiomeLayout {
                        size,
                        blend,
                        trees: factor,
                        sea,
                    },
                    biomes,
                    trees,
                }
            }
            [other] => panic!("bytes that `encode` wrote: land {other}"),
        };
        Self { seed, land }
    }
}

/// The next `N` bytes of `bytes`, which moves past them.
pub(crate) fn take<const N: usize>(bytes: &mut &[u8]) -> [u8; N] {
    let (&head, rest) = bytes
        .split_first_chunk()
        .expect("bytes that `encode` wrote");
    *bytes = rest;
    head
}

/// The ground of one block column: what [`Generator::ground`] answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ground {
    /// The height of the surface block.
    pub height: i64,
    /// The index of the column's biome in [`Biomes::as_slice`]; `None` in the
    /// hills.
    pub biome: Option<usize>,
    /// The height of the top block of the water over the column, where the
    /// sea's level is above the surface; `None` elsewhere, and where the sea's
    /// water is air.
    pub water: Option<i64>,
}

/// What answers [`Generator::ground`], with its noise built once.
enum Survey {
    Hills(Terrain, Fractal),
    Biomes(Arc<BiomeField>),
}

/// Generates chunks by running an ordered list of [`Stage`]s over each one.
pub struct Generator {
    /// Each stage with its seed, in running order.
    stages: Vec<(u64, Box<dyn Stage>)>,
    /// What the engine's stage keeps of the columns it has worked out; empty,
    /// and unused, in a generator of other stages.
    columns: Arc<Columns>,
    /// What the tree stage keeps; empty, and unused, without one.
    trees: Arc<TreeStores>,
    /// `None` in a generator of other stages.
    survey: Option<Survey>,
}

impl Generator {
    /// A generator that runs the engine's stages for the land of `def`, with
    /// its settings clamped to their ranges ([`WorldGenDef::clamped`]).
    ///
    /// It keeps the heights and biomes of the last 1024 chunk columns it
    /// worked out, about 5 MB, for the chunks above and below them. With
    /// trees it also keeps the candidates and the trees of up to 2048 chunk
    /// columns each, at most 262 144 of each (about 8 MB, the oldest leaving
    /// first), for the chunks near them. None of it changes a block.
    pub fn new(def: &WorldGenDef) -> Self {
        Self::with_tree_stores(def, TreeStores::default())
    }

    /// As [`new`](Self::new), keeping the trees in `stores`.
    fn with_tree_stores(def: &WorldGenDef, stores: TreeStores) -> Self {
        let WorldGenDef { seed, land } = def.clone().clamped();
        let stores = Arc::new(stores);
        match land {
            Land::Hills(terrain) => {
                let stage = Terrain::new(terrain);
                let columns = stage.columns();
                let mut generator = Self::with_stages(seed, vec![Box::new(stage)]);
                // The seed the stage is given, so that the two agree.
                let terrain = Terrain::new(terrain);
                let noise = terrain.noise(generator.stages[0].0);
                generator.columns = columns;
                generator.survey = Some(Survey::Hills(terrain, noise));
                generator
            }
            Land::Biomes {
                layout,
                biomes,
                trees,
            } => {
                // One noise for the stages and `ground`, seeded as the biomes
                // stage is.
                let field = Arc::new(BiomeField::new(
                    seed::stage_seed(seed, BiomeStage::NAME),
                    layout,
                    &biomes,
                ));
                let stage = BiomeStage::new(Arc::clone(&field));
                let columns = stage.columns();
                let mut stages: Vec<Box<dyn Stage>> = vec![Box::new(stage)];
                // Empty when the factor is 0.
                if !trees.is_empty() {
                    stages.push(Box::new(TreeStage::new(
                        trees,
                        layout.trees,
                        Arc::clone(&field),
                        Arc::clone(&columns),
                        Arc::clone(&stores),
                    )));
                }
                let mut generator = Self::with_stages(seed, stages);
                generator.columns = columns;
                generator.trees = stores;
                generator.survey = Some(Survey::Biomes(field));
                generator
            }
        }
    }

    /// As [`new`](Self::new), with each of the tree stage's stores keeping at
    /// most `columns` chunk columns and `candidates` entries, for tests to
    /// fill them.
    #[cfg(test)]
    pub(crate) fn with_tree_limits(def: &WorldGenDef, columns: usize, candidates: usize) -> Self {
        Self::with_tree_stores(def, TreeStores::new(columns, candidates))
    }

    /// The store of the trees, for tests to look into.
    #[cfg(test)]
    pub(crate) fn tree_stores(&self) -> &TreeStores {
        &self.trees
    }

    /// The ground of the block column `(x, z)`, the same as the chunks have,
    /// worked out for that column alone: the kept columns are neither read nor
    /// filled. `None` in a generator made by
    /// [`with_stages`](Self::with_stages), which knows nothing of its stages'
    /// ground.
    pub fn ground(&self, x: i64, z: i64) -> Option<Ground> {
        self.survey.as_ref().map(|survey| match survey {
            Survey::Hills(terrain, noise) => Ground {
                height: terrain.height(noise, x, z),
                biome: None,
                water: None,
            },
            Survey::Biomes(field) => {
                let spot = field.at(x, z);
                Ground {
                    height: spot.height,
                    biome: Some(spot.biome),
                    water: field
                        .sea_over(spot.height)
                        .filter(|sea| sea.water != BlockId::AIR)
                        .map(Sea::level_block),
                }
            }
        })
    }

    /// A generator that runs `stages` in the order given, in the world of seed
    /// `seed`.
    ///
    /// # Panics
    ///
    /// Panics if a stage's name is not `namespace:name`
    /// ([`is_valid_name`]) or if two stages have the same name: both are
    /// mistakes in the code that lists them, not input.
    pub fn with_stages(seed: u64, stages: Vec<Box<dyn Stage>>) -> Self {
        // Read once, so the name checked is the name the seed comes from.
        let names: Vec<String> = stages.iter().map(|s| s.name().to_owned()).collect();
        for (i, name) in names.iter().enumerate() {
            assert!(
                is_valid_name(name),
                "stage name {name:?} is not `namespace:name`"
            );
            assert!(
                !names[..i].contains(name),
                "stage name {name:?} is used twice"
            );
        }
        let stages = stages
            .into_iter()
            .zip(&names)
            .map(|(stage, name)| (seed::stage_seed(seed, name), stage))
            .collect();
        Self {
            stages,
            columns: Arc::default(),
            trees: Arc::default(),
            survey: None,
        }
    }

    /// Throws away everything kept of chunk columns, their heights and
    /// their trees, to free the memory: for a
    /// generator that stays alive with few chunks left to make. What it
    /// generates does not change.
    pub fn forget_columns(&self) {
        self.columns.clear();
        self.trees.clear();
    }

    /// The number of chunk columns whose heights are kept now, at most 1024.
    pub fn kept_columns(&self) -> usize {
        self.columns.len()
    }

    /// The store of them, for tests to look into.
    #[cfg(test)]
    pub(crate) fn columns(&self) -> &Columns {
        &self.columns
    }

    /// Generates the chunk at `pos` into `out`: clears it to air, then runs the
    /// stages in order. What `out` held before does not matter, so one can be
    /// reused from chunk to chunk. A chunk that comes out as a single block is
    /// left compact ([`ChunkBlocks::compact`]).
    pub fn generate(&self, pos: ChunkPos, out: &mut ChunkBlocks) {
        out.fill(BlockId::AIR);
        for (stage_seed, stage) in &self.stages {
            stage.run(&StageContext::new(pos, *stage_seed), out);
        }
        out.compact();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use hive_world::{BlockProperties, LocalPos, RegistryBuilder};

    use super::*;

    /// What a stage saw: its name, position, two seeds and the block it found
    /// at the probed position.
    #[derive(Debug, Clone, PartialEq)]
    struct Seen {
        name: &'static str,
        position: ChunkPos,
        stage_seed: u64,
        chunk_seed: u64,
        found: BlockId,
    }

    type Log = Arc<Mutex<Vec<Seen>>>;

    /// Logs what it sees and writes `writes` at the probed position.
    struct Probe {
        name: &'static str,
        writes: BlockId,
        log: Log,
    }

    impl Stage for Probe {
        fn name(&self) -> &str {
            self.name
        }

        fn run(&self, context: &StageContext, blocks: &mut ChunkBlocks) {
            self.log.lock().unwrap().push(Seen {
                name: self.name,
                position: context.position(),
                stage_seed: context.stage_seed(),
                chunk_seed: context.chunk_seed(),
                found: blocks.get(probed()),
            });
            blocks.set(probed(), self.writes);
        }
    }

    fn probed() -> LocalPos {
        LocalPos::new(1, 2, 3).expect("in range")
    }

    fn pos(x: i64, y: i64, z: i64) -> ChunkPos {
        ChunkPos::new(x, y, z).expect("in range")
    }

    fn two_blocks() -> [BlockId; 2] {
        let mut registry = RegistryBuilder::new();
        ["test:stone", "test:dirt"].map(|name| {
            let properties = BlockProperties {
                color: [0.5; 3],
                opaque: true,
                textures: None,
            };
            registry.register(name, properties).expect("a new name")
        })
    }

    fn probe(name: &'static str, writes: BlockId, log: &Log) -> Box<dyn Stage> {
        Box::new(Probe {
            name,
            writes,
            log: Arc::clone(log),
        })
    }

    #[test]
    fn a_definition_survives_its_bytes() {
        let [surface, soil] = two_blocks();
        // No setting equal to another, so that two swapped ones show; numbers
        // that are not integers, and ones out of range, which `encode` keeps.
        let def = WorldGenDef {
            seed: 0x0123_4567_89ab_cdef,
            land: Land::Hills(TerrainDef {
                base_height: -10.5,
                amplitude: 5000.25,
                wavelength: 97.3,
                octaves: 9,
                roughness: -0.0,
                soil_depth: 33,
                surface,
                soil,
                rock: BlockId::AIR,
            }),
        };
        let mut bytes = Vec::new();
        def.encode(&mut bytes);
        bytes.push(0xBB);
        let mut rest = bytes.as_slice();
        let back = WorldGenDef::decode(&mut rest);
        assert_eq!(rest, [0xBB]);
        assert_eq!(back, def);
        let Land::Hills(terrain) = back.land else {
            panic!("hills");
        };
        assert_eq!(terrain.roughness.to_bits(), (-0.0_f32).to_bits());
    }

    #[test]
    fn stages_run_in_order_on_a_cleared_chunk() {
        let [stone, dirt] = two_blocks();
        let log = Log::default();
        let generator = Generator::with_stages(
            1,
            vec![probe("test:a", stone, &log), probe("test:b", dirt, &log)],
        );
        let mut out = ChunkBlocks::new();
        out.fill(dirt);

        generator.generate(pos(4, -5, 6), &mut out);

        let seen = log.lock().unwrap();
        let order: Vec<_> = seen.iter().map(|s| (s.name, s.found)).collect();
        assert_eq!(order, [("test:a", BlockId::AIR), ("test:b", stone)]);
        assert!(seen.iter().all(|s| s.position == pos(4, -5, 6)));
        let written: Vec<_> = out.blocks().filter(|&(_, id)| id != BlockId::AIR).collect();
        assert_eq!(written, [(probed(), dirt)]);
    }

    /// Writes one block into every position, one by one.
    struct Paint(BlockId);

    impl Stage for Paint {
        #[allow(clippy::unnecessary_literal_bound)]
        fn name(&self) -> &str {
            "test:paint"
        }

        fn run(&self, _: &StageContext, blocks: &mut ChunkBlocks) {
            let all: Vec<LocalPos> = blocks.blocks().map(|(local, _)| local).collect();
            for local in all {
                blocks.set(local, self.0);
            }
        }
    }

    #[test]
    fn a_chunk_written_block_by_block_into_one_block_comes_out_compact() {
        let [stone, _] = two_blocks();
        let mut out = ChunkBlocks::new();
        Generator::with_stages(1, vec![Box::new(Paint(stone))]).generate(pos(0, 0, 0), &mut out);
        assert!(format!("{out:?}").contains("compact: true"), "{out:?}");
        assert!(out.blocks().all(|(_, id)| id == stone));
    }

    #[test]
    fn a_stage_s_seeds_do_not_depend_on_the_other_stages() {
        let [stone, _] = two_blocks();
        let seeds_of_b = |names: &[&'static str]| {
            let log = Log::default();
            let stages = names.iter().map(|n| probe(n, stone, &log)).collect();
            Generator::with_stages(9, stages).generate(pos(1, 2, 3), &mut ChunkBlocks::new());
            let seen = log.lock().unwrap();
            let b = seen.iter().find(|s| s.name == "test:b").expect("b ran");
            (b.stage_seed, b.chunk_seed)
        };
        let alone = seeds_of_b(&["test:b"]);
        assert_eq!(alone, seeds_of_b(&["test:a", "test:b"]));
        assert_eq!(alone, seeds_of_b(&["test:b", "test:c"]));
        assert_eq!(alone, seeds_of_b(&["test:c", "test:b", "test:a"]));
    }

    #[test]
    fn a_context_s_seeds_come_from_the_world_the_name_and_the_position() {
        let [stone, _] = two_blocks();
        let log = Log::default();
        for (world, chunk) in [(1, pos(0, 0, 0)), (1, pos(1, 0, 0)), (2, pos(0, 0, 0))] {
            Generator::with_stages(world, vec![probe("test:a", stone, &log)])
                .generate(chunk, &mut ChunkBlocks::new());
        }
        let seen = log.lock().unwrap();
        let [first, moved, other_world] = &seen[..] else {
            panic!("three runs: {seen:?}");
        };
        assert_eq!(first.stage_seed, seed::stage_seed(1, "test:a"));
        assert_eq!(first.stage_seed, moved.stage_seed);
        assert_ne!(first.chunk_seed, moved.chunk_seed);
        assert_ne!(first.stage_seed, other_world.stage_seed);
        assert_ne!(first.chunk_seed, other_world.chunk_seed);
    }

    #[test]
    #[should_panic(expected = "is not `namespace:name`")]
    fn a_malformed_name_panics() {
        Generator::with_stages(1, vec![probe("terrain", BlockId::AIR, &Log::default())]);
    }

    #[test]
    #[should_panic(expected = "is used twice")]
    fn a_repeated_name_panics() {
        let log = Log::default();
        let stages = ["test:a", "test:b", "test:a"]
            .map(|name| probe(name, BlockId::AIR, &log))
            .into();
        Generator::with_stages(1, stages);
    }
}
