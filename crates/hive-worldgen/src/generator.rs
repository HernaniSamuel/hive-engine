//! The ordered stages that make a chunk (ADR 0019), and the definition a game
//! gives to get the engine's own (ADR 0025).

use std::sync::Arc;

use hive_noise::named_seed;
use hive_world::{BlockId, ChunkBlocks, ChunkPos, is_valid_name};

use crate::atlas::{Atlas, MAX_LIMIT, MAX_SIDE, Placed};
use crate::biomes::{BiomeField, BiomeLayout, BiomeStage, Biomes};
#[cfg(test)]
use crate::columns::Columns;
use crate::land::{Ground, Survey};
use crate::sea::Sea;
use crate::stage::{LandView, Stage, StageContext, StageError};
use crate::terrain::{Hills, Terrain, TerrainDef};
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
    /// Nothing, and no stage of the engine's: air, but for what a game's own
    /// stages write ([`Generator::with_game_stages`]). It has no ground.
    Empty,
}

/// The bytes that say which [`Land`] follows.
const HILLS: u8 = 0;
const BIOMES: u8 = 1;
const EMPTY: u8 = 2;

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
            Land::Empty => Land::Empty,
        };
        Self { land, ..self }
    }

    /// The seed a generator of this definition gives the stage called `name`
    /// ([`StageContext::stage_seed`](crate::StageContext::stage_seed)), for
    /// whoever must know it before the first chunk.
    pub fn stage_seed(&self, name: &str) -> u64 {
        named_seed(self.seed, name)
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
            Land::Empty => out.push(EMPTY),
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
            [EMPTY] => Land::Empty,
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

/// Generates chunks by running an ordered list of [`Stage`]s over each one.
pub struct Generator {
    /// The stages in running order, the ground of the land, the maps and what
    /// the stages made of the ground, with what is kept of them.
    atlas: Arc<Atlas>,
    /// What the tree stage keeps; empty, and unused, without one.
    trees: Arc<TreeStores>,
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
        Self::with_game_stages(def, Vec::new(), Vec::new())
    }

    /// As [`new`](Self::new), with stages of the game's among the engine's
    /// (ADR 0055): those that lay the land, then `before_trees`, the trees and
    /// `after_trees`, each list in its order. Where there are no trees, or no
    /// land ([`Land::Empty`]), the two lists still run, one after the other.
    ///
    /// The stages may shape the ground before the land is laid on it
    /// ([`Stage::shape`]), all of them before the first block is written.
    ///
    /// It also keeps the last 4096 regions of the stages' maps
    /// ([`Stage::map`]), at most 64 MiB of them, and what the stages made of the
    /// ground of the last 2048 chunk columns, at most 16 MB.
    ///
    /// # Panics
    ///
    /// Panics if a stage's name is not `namespace:name` ([`is_valid_name`]) or
    /// if two stages have the same name, the engine's included, or if a
    /// [`Stage::map_side`] is not a power of two up to 256 or a
    /// [`Stage::shapes`] is above 256: all are mistakes in the code that lists
    /// them, not input.
    pub fn with_game_stages(
        def: &WorldGenDef,
        before_trees: Vec<Box<dyn Stage>>,
        after_trees: Vec<Box<dyn Stage>>,
    ) -> Self {
        Self::build(def, before_trees, after_trees, TreeStores::default())
    }

    /// A generator that runs `stages` in the order given, in the world of seed
    /// `seed`, over [`Land::Empty`].
    ///
    /// # Panics
    ///
    /// As [`with_game_stages`](Self::with_game_stages).
    pub fn with_stages(seed: u64, stages: Vec<Box<dyn Stage>>) -> Self {
        let land = Land::Empty;
        Self::with_game_stages(&WorldGenDef { seed, land }, stages, Vec::new())
    }

    /// As [`with_game_stages`](Self::with_game_stages), keeping the trees in
    /// `stores`.
    fn build(
        def: &WorldGenDef,
        before_trees: Vec<Box<dyn Stage>>,
        after_trees: Vec<Box<dyn Stage>>,
        stores: TreeStores,
    ) -> Self {
        let WorldGenDef { seed, land } = def.clone().clamped();
        let stores = Arc::new(stores);
        let place = |stage: Box<dyn Stage>| {
            let name = stage.name().to_owned();
            assert!(
                is_valid_name(&name),
                "stage name {name:?} is not `namespace:name`"
            );
            let side = stage.map_side();
            assert!(
                side.is_none_or(|side| side.is_power_of_two() && side <= MAX_SIDE),
                "the map of {name:?} has regions of {side:?} chunks"
            );
            let limit = stage.shapes();
            assert!(
                limit.is_none_or(|limit| limit <= MAX_LIMIT),
                "{name:?} moves the ground by {limit:?} blocks, more than {MAX_LIMIT}"
            );
            Placed {
                seed: named_seed(seed, &name),
                name,
                side,
                limit,
                stage,
            }
        };
        let before_trees: Vec<Placed> = before_trees.into_iter().map(place).collect();
        let after_trees: Vec<Placed> = after_trees.into_iter().map(place).collect();
        // The land's heights are bounded with what every stage may add to them.
        let moved: i64 = before_trees
            .iter()
            .chain(&after_trees)
            .filter_map(|placed| placed.limit)
            .map(i64::from)
            .sum();
        let mut survey = None;
        let mut land_stage: Option<Box<dyn Stage>> = None;
        let mut tree_stage: Option<Box<dyn Stage>> = None;
        // One noise for the stage that lays the land and for whoever asks
        // about it, seeded as that stage is.
        match land {
            Land::Hills(terrain) => {
                let hills = Arc::new(Hills::new(named_seed(seed, Terrain::NAME), terrain));
                let ground = survey.insert(Survey::of_hills(Arc::clone(&hills), moved));
                land_stage = Some(Box::new(Terrain::new(hills, Arc::clone(ground))));
            }
            Land::Biomes {
                layout,
                biomes,
                trees,
            } => {
                let field = Arc::new(BiomeField::new(
                    named_seed(seed, BiomeStage::NAME),
                    layout,
                    &biomes,
                ));
                let ground = survey.insert(Survey::of_biomes(Arc::clone(&field), moved));
                land_stage = Some(Box::new(BiomeStage::new(field, Arc::clone(ground))));
                // Empty when the factor is 0.
                if !trees.is_empty() {
                    tree_stage = Some(Box::new(TreeStage::new(
                        trees,
                        layout.trees,
                        &biomes,
                        ground.bounds(),
                        Arc::clone(&stores),
                    )));
                }
            }
            Land::Empty => {}
        }
        let stages: Vec<Placed> = land_stage
            .map(place)
            .into_iter()
            .chain(before_trees)
            .chain(tree_stage.map(place))
            .chain(after_trees)
            .collect();
        for (index, Placed { name, .. }) in stages.iter().enumerate() {
            assert!(
                stages[..index].iter().all(|placed| placed.name != *name),
                "stage name {name:?} is used twice"
            );
        }
        Self {
            atlas: Arc::new(Atlas::new(survey, stages)),
            trees: stores,
        }
    }

    /// As [`new`](Self::new), with each of the tree stage's stores keeping at
    /// most `columns` chunk columns and `candidates` entries, for tests to
    /// fill them.
    #[cfg(test)]
    pub(crate) fn with_tree_limits(def: &WorldGenDef, columns: usize, candidates: usize) -> Self {
        let stores = TreeStores::new(columns, candidates);
        Self::build(def, Vec::new(), Vec::new(), stores)
    }

    /// The store of the trees, for tests to look into.
    #[cfg(test)]
    pub(crate) fn tree_stores(&self) -> &TreeStores {
        &self.trees
    }

    /// The ground of the block column `(x, z)` in the engine's land alone,
    /// worked out for that column alone: the kept columns are neither read nor
    /// filled. `None` with [`Land::Empty`].
    ///
    /// Where a stage shapes the ground ([`Stage::shape`]) the chunks may have
    /// another one, which [`StageContext::ground`] gives; without such a stage
    /// the two are the same.
    pub fn ground(&self, x: i64, z: i64) -> Option<Ground> {
        self.atlas.land().map(|land| land.at(x, z))
    }

    /// Throws away everything kept of chunk columns, their heights, their trees
    /// and what the stages made of their ground, and the regions of the stages'
    /// maps, to free the memory: for a generator that stays alive with few
    /// chunks left to make. What it generates does not change.
    pub fn forget_columns(&self) {
        if let Some(land) = self.atlas.land() {
            land.columns().clear();
        }
        self.atlas.clear();
        self.trees.clear();
    }

    /// The number of chunk columns whose heights are kept now, at most 1024.
    pub fn kept_columns(&self) -> usize {
        self.atlas.land().map_or(0, |land| land.columns().len())
    }

    /// The store of them, for tests to look into.
    #[cfg(test)]
    pub(crate) fn columns(&self) -> &Columns {
        self.atlas.land().expect("a land").columns()
    }

    /// The number of regions of maps kept, and their bytes.
    #[cfg(test)]
    pub(crate) fn kept_regions(&self) -> [usize; 2] {
        self.atlas.kept()
    }

    /// The number of chunk columns whose shape is kept.
    #[cfg(test)]
    pub(crate) fn kept_shapes(&self) -> usize {
        self.atlas.kept_shapes()
    }

    /// Generates the chunk at `pos` into `out`: clears it to air, then runs the
    /// stages in order. What `out` held before does not matter, so one can be
    /// reused from chunk to chunk. A chunk that comes out as a single block is
    /// left compact ([`ChunkBlocks::compact`]).
    ///
    /// # Errors
    ///
    /// The error of the first stage that fails, on the ground of the chunk's
    /// column, on the chunk, on the region of its map that holds it or on what
    /// another one asked of it, after which no other runs; `out` then holds a
    /// chunk half made, not to be used. The engine's stages never fail by
    /// themselves.
    pub fn generate(&self, pos: ChunkPos, out: &mut ChunkBlocks) -> Result<(), StageError> {
        out.fill(BlockId::AIR);
        let mut land = LandView::new(Arc::clone(&self.atlas), pos, 0);
        // Also where no stage will look at the ground, as high in the sky: so a
        // stage is only asked for a shape while another runs if that is of
        // another chunk column. Nothing is done if no stage shapes the ground.
        land.shape()?;
        for (index, placed) in self.atlas.stages().iter().enumerate() {
            let land = land.of_stage(index);
            // Before the stage runs, also where it will not read it: so a stage
            // is only asked for a region while it runs if that is another one.
            land.map(0, 0)?;
            placed.stage.run(&StageContext::new(land), out)?;
        }
        out.compact();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use hive_world::{BlockProperties, LocalPos, RegistryBuilder};

    use super::*;
    use crate::stage::Scripted;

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

        fn run(
            &self,
            context: &StageContext<'_>,
            blocks: &mut ChunkBlocks,
        ) -> Result<(), StageError> {
            self.log.lock().unwrap().push(Seen {
                name: self.name,
                position: context.position(),
                stage_seed: context.stage_seed(),
                chunk_seed: context.chunk_seed(),
                found: blocks.get(probed()),
            });
            blocks.set(probed(), self.writes);
            Ok(())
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

        generator
            .generate(pos(4, -5, 6), &mut out)
            .expect("no stage fails");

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

        fn run(&self, _: &StageContext<'_>, blocks: &mut ChunkBlocks) -> Result<(), StageError> {
            let all: Vec<LocalPos> = blocks.blocks().map(|(local, _)| local).collect();
            for local in all {
                blocks.set(local, self.0);
            }
            Ok(())
        }
    }

    #[test]
    fn a_chunk_written_block_by_block_into_one_block_comes_out_compact() {
        let [stone, _] = two_blocks();
        let mut out = ChunkBlocks::new();
        Generator::with_stages(1, vec![Box::new(Paint(stone))])
            .generate(pos(0, 0, 0), &mut out)
            .expect("no stage fails");
        assert!(format!("{out:?}").contains("compact: true"), "{out:?}");
        assert!(out.blocks().all(|(_, id)| id == stone));
    }

    #[test]
    fn a_stage_s_seeds_do_not_depend_on_the_other_stages() {
        let [stone, _] = two_blocks();
        let seeds_of_b = |names: &[&'static str]| {
            let log = Log::default();
            let stages = names.iter().map(|n| probe(n, stone, &log)).collect();
            Generator::with_stages(9, stages)
                .generate(pos(1, 2, 3), &mut ChunkBlocks::new())
                .expect("no stage fails");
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
                .generate(chunk, &mut ChunkBlocks::new())
                .expect("no stage fails");
        }
        let seen = log.lock().unwrap();
        let [first, moved, other_world] = &seen[..] else {
            panic!("three runs: {seen:?}");
        };
        assert_eq!(first.stage_seed, named_seed(1, "test:a"));
        let def = WorldGenDef {
            seed: 1,
            land: Land::Empty,
        };
        assert_eq!(first.stage_seed, def.stage_seed("test:a"));
        assert_eq!(first.stage_seed, moved.stage_seed);
        assert_ne!(first.chunk_seed, moved.chunk_seed);
        assert_ne!(first.stage_seed, other_world.stage_seed);
        assert_ne!(first.chunk_seed, other_world.chunk_seed);
    }

    #[test]
    fn an_empty_land_is_air_without_ground_and_survives_its_bytes() {
        let def = WorldGenDef {
            seed: 0x0123_4567_89ab_cdef,
            land: Land::Empty,
        };
        let mut bytes = Vec::new();
        def.encode(&mut bytes);
        bytes.push(0xBB);
        let mut rest = bytes.as_slice();
        assert_eq!(WorldGenDef::decode(&mut rest), def);
        assert_eq!(rest, [0xBB]);
        assert_eq!(def.clone().clamped(), def);

        let generator = Generator::new(&def);
        assert_eq!(generator.ground(0, 0), None);
        let [stone, _] = two_blocks();
        let mut out = ChunkBlocks::new();
        for y in [ChunkPos::MIN, -1, 0, ChunkPos::MAX] {
            out.set(probed(), stone);
            generator
                .generate(pos(0, y, 0), &mut out)
                .expect("no stage fails");
            assert!(out.blocks().all(|(_, id)| id == BlockId::AIR));
            assert!(format!("{out:?}").contains("compact: true"), "{out:?}");
        }
        generator.forget_columns();
        assert_eq!(generator.kept_columns(), 0);
    }

    #[test]
    fn a_stage_over_an_empty_land_has_no_ground_and_writes_alone() {
        let [stone, dirt] = two_blocks();
        let def = WorldGenDef {
            seed: 1,
            land: Land::Empty,
        };
        let writes = move |context: &StageContext<'_>, blocks: &mut ChunkBlocks| {
            assert_eq!(context.ground(0, 0), Ok(None));
            assert!(matches!(context.chunk_ground(0, 0), Ok(None)));
            blocks.set(probed(), stone);
            Ok(())
        };
        let log = Log::default();
        // With no trees between them, the lists still run one after the other.
        let generator = Generator::with_game_stages(
            &def,
            vec![Box::new(Scripted("test:a", writes))],
            vec![probe("test:b", dirt, &log)],
        );
        let mut out = ChunkBlocks::new();
        generator
            .generate(pos(0, 0, 0), &mut out)
            .expect("no stage fails");
        assert_eq!(log.lock().unwrap()[0].found, stone);
        let written: Vec<_> = out.blocks().filter(|&(_, id)| id != BlockId::AIR).collect();
        assert_eq!(written, [(probed(), dirt)]);
    }

    #[test]
    fn an_error_stops_the_chunk_and_names_its_stage() {
        let [stone, _] = two_blocks();
        let log = Log::default();
        // Fails in one chunk only.
        let fails = |context: &StageContext<'_>, _: &mut ChunkBlocks| {
            if context.position() == pos(1, 0, 0) {
                return Err(context.error("out of islands"));
            }
            Ok(())
        };
        let generator = Generator::with_stages(
            1,
            vec![
                probe("test:before", stone, &log),
                Box::new(Scripted("test:fails", fails)),
                probe("test:after", stone, &log),
            ],
        );
        let ran = || -> Vec<&str> { log.lock().unwrap().drain(..).map(|s| s.name).collect() };
        let mut out = ChunkBlocks::new();
        let error = generator
            .generate(pos(1, 0, 0), &mut out)
            .expect_err("the stage fails there");
        assert_eq!(
            error,
            StageError {
                stage: "test:fails".to_owned(),
                why: "out of islands".to_owned(),
            }
        );
        assert_eq!(
            error.to_string(),
            "the stage \"test:fails\" failed: out of islands"
        );
        assert_eq!(ran(), ["test:before"]);
        // The next chunk starts clean.
        generator
            .generate(pos(2, 0, 0), &mut out)
            .expect("no stage fails");
        assert_eq!(ran(), ["test:before", "test:after"]);
    }

    #[test]
    #[should_panic(expected = "\"hive:terrain\" is used twice")]
    fn a_game_s_stage_with_the_name_of_an_engine_s_panics() {
        let [surface, soil] = two_blocks();
        let def = WorldGenDef {
            seed: 1,
            land: Land::Hills(TerrainDef {
                base_height: 0.0,
                amplitude: 1.0,
                wavelength: 64.0,
                octaves: 1,
                roughness: 0.5,
                soil_depth: 1,
                surface,
                soil,
                rock: soil,
            }),
        };
        let stage = probe("hive:terrain", soil, &Log::default());
        Generator::with_game_stages(&def, vec![stage], Vec::new());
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
