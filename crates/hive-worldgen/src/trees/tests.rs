use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use hive_world::{BlockProperties, RegistryBuilder, WorldPos};

use super::*;
use crate::atlas::{Atlas, Placed};
use crate::biomes::{Biome, BiomeField, BiomeLayout, HighGround, Spot};
use crate::generator::{Generator, Land, WorldGenDef};
use crate::land::Survey;
use crate::stage::{LandView, Scripted};
use crate::terrain::TerrainDef;

const SEED: u64 = 7;

/// Grass, dirt, stone, sand, snow, frost, wood, leaves, needles and cactus.
fn blocks() -> [BlockId; 10] {
    let mut registry = RegistryBuilder::new();
    [
        "test:grass",
        "test:dirt",
        "test:stone",
        "test:sand",
        "test:snow",
        "test:frost",
        "test:wood",
        "test:leaves",
        "test:needles",
        "test:cactus",
    ]
    .map(|name| {
        let properties = BlockProperties {
            color: [0.5; 3],
            opaque: true,
            textures: None,
        };
        registry.register(name, properties).expect("a new name")
    })
}

fn biome(
    name: &str,
    climate: [f32; 2],
    (base_height, amplitude, wavelength): (f32, f32, f32),
    [surface, soil]: [BlockId; 2],
) -> Biome {
    let [_, _, stone, ..] = blocks();
    Biome {
        name: name.to_owned(),
        temperature: climate[0],
        humidity: climate[1],
        land: TerrainDef {
            base_height,
            amplitude,
            wavelength,
            octaves: 4,
            roughness: 0.45,
            soil_depth: 3,
            surface,
            soil,
            rock: stone,
        },
        high: None,
    }
}

/// The plan's five biomes: the four of M20 and the forest.
fn table() -> Vec<Biome> {
    let [grass, dirt, stone, sand, snow, frost, ..] = blocks();
    let mut mountains = biome(
        "test:mountains",
        [0.35, 0.35],
        (150.0, 130.0, 420.0),
        [stone, stone],
    );
    mountains.high = Some(HighGround {
        from: 170.0,
        surface: snow,
        soil: snow,
    });
    vec![
        biome(
            "test:plains",
            [0.55, 0.60],
            (68.0, 10.0, 220.0),
            [grass, dirt],
        ),
        biome(
            "test:desert",
            [0.85, 0.20],
            (72.0, 16.0, 140.0),
            [sand, sand],
        ),
        mountains,
        biome(
            "test:tundra",
            [0.12, 0.60],
            (70.0, 14.0, 260.0),
            [frost, dirt],
        ),
        biome(
            "test:forest",
            [0.50, 0.82],
            (74.0, 18.0, 200.0),
            [grass, dirt],
        ),
    ]
}

fn tree(
    name: &str,
    trunk: BlockId,
    height: [u8; 2],
    crown: Option<Crown>,
    spacing: u8,
    on: &[BlockId],
    grows: &[(&str, f32)],
) -> Tree {
    Tree {
        name: name.to_owned(),
        trunk,
        height,
        crown,
        spacing,
        on: on.to_vec(),
        grows: grows
            .iter()
            .map(|&(biome, density)| (biome.to_owned(), density))
            .collect(),
    }
}

/// The plan's three trees.
fn kinds() -> Vec<Tree> {
    let [
        grass,
        _,
        stone,
        sand,
        _,
        frost,
        wood,
        leaves,
        needles,
        cactus,
    ] = blocks();
    vec![
        tree(
            "test:oak",
            wood,
            [7, 10],
            Some(Crown {
                leaves,
                shape: CrownShape::Ball { radius: 3 },
            }),
            5,
            &[grass],
            &[("test:forest", 40.0), ("test:plains", 1.5)],
        ),
        tree(
            "test:pine",
            wood,
            [10, 15],
            Some(Crown {
                leaves: needles,
                shape: CrownShape::Cone {
                    radius: 3,
                    height: 8,
                },
            }),
            4,
            &[grass, frost, stone],
            &[
                ("test:tundra", 5.0),
                ("test:mountains", 4.0),
                ("test:forest", 4.0),
            ],
        ),
        tree(
            "test:cactus",
            cactus,
            [2, 4],
            None,
            6,
            &[sand],
            &[("test:desert", 2.0)],
        ),
    ]
}

/// Zones small enough for a test to cross every biome.
const LAYOUT: BiomeLayout = BiomeLayout {
    size: 128.0,
    blend: 0.12,
    trees: 1.0,
    sea: None,
};

fn definition_of(
    seed: u64,
    layout: BiomeLayout,
    biomes: Vec<Biome>,
    trees: Vec<Tree>,
) -> WorldGenDef {
    let biomes = Biomes::new(biomes);
    let trees = Trees::new(trees, &biomes);
    WorldGenDef {
        seed,
        land: Land::Biomes {
            layout,
            biomes,
            trees,
        },
    }
}

fn definition() -> WorldGenDef {
    definition_of(SEED, LAYOUT, table(), kinds())
}

/// The parts of a definition of biomes.
fn parts(def: &WorldGenDef) -> (BiomeLayout, Biomes, Trees) {
    let Land::Biomes {
        layout,
        biomes,
        trees,
    } = &def.land
    else {
        panic!("biomes");
    };
    (*layout, biomes.clone(), trees.clone())
}

/// What the tree stage of a definition is given, its seed and its ground, as
/// for the chunk (0, 0, 0): the chunk changes no candidate.
struct Given(LandView);

impl Given {
    fn new(seed: u64, survey: Arc<Survey>) -> Self {
        // In the place of the tree stage, which the test calls itself.
        let stage = Box::new(Scripted(
            TreeStage::NAME,
            |_: &StageContext<'_>, _: &mut _| Ok(()),
        ));
        let placed = Placed {
            name: TreeStage::NAME.to_owned(),
            seed,
            side: None,
            limit: None,
            stage,
        };
        let atlas = Atlas::new(Some(survey), vec![placed]);
        Self(LandView::new(Arc::new(atlas), pos(0, 0, 0), 0))
    }

    fn context(&self) -> StageContext<'_> {
        StageContext::new(&self.0)
    }
}

/// The tree stage of `def` with stores of its own, and what it is given.
fn stage(def: &WorldGenDef) -> (TreeStage, Given) {
    let (layout, biomes, trees) = parts(def);
    let field = BiomeField::new(named_seed(def.seed, "hive:biomes"), layout, &biomes);
    let survey = Survey::of_biomes(Arc::new(field), 0);
    let stage = TreeStage::new(
        trees,
        layout.trees,
        &biomes,
        survey.bounds(),
        Arc::default(),
    );
    let seed = named_seed(def.seed, "hive:trees");
    (stage, Given::new(seed, survey))
}

fn pos(x: i64, y: i64, z: i64) -> ChunkPos {
    ChunkPos::new(x, y, z).expect("in range")
}

fn generate(generator: &Generator, at: ChunkPos) -> ChunkBlocks {
    let mut out = ChunkBlocks::new();
    generator.generate(at, &mut out).expect("no stage fails");
    out
}

/// The chunks of the columns `xs` × `zs`, from the height chunks `ys`.
fn box_of(
    xs: std::ops::Range<i64>,
    ys: std::ops::Range<i64>,
    zs: std::ops::Range<i64>,
) -> Vec<ChunkPos> {
    let mut chunks = Vec::new();
    for x in xs {
        for y in ys.clone() {
            for z in zs.clone() {
                chunks.push(pos(x, y, z));
            }
        }
    }
    chunks
}

fn generate_all(generator: &Generator, chunks: &[ChunkPos]) -> BTreeMap<ChunkPos, ChunkBlocks> {
    chunks
        .iter()
        .map(|&at| (at, generate(generator, at)))
        .collect()
}

/// The block at a position of the chunks generated.
fn block_at(chunks: &BTreeMap<ChunkPos, ChunkBlocks>, at: WorldPos) -> Option<BlockId> {
    chunks.get(&at.chunk()).map(|blocks| blocks.get(at.local()))
}

/// Every candidate of a box of chunk columns, by the stage's own search.
fn candidates_in(
    stage: &TreeStage,
    given: &Given,
    xs: std::ops::Range<i64>,
    zs: std::ops::Range<i64>,
) -> Vec<Candidate> {
    xs.flat_map(|x| zs.clone().map(move |z| [x, z]))
        .flat_map(|key| {
            let found = stage.candidates(&given.context(), key);
            found.expect("no stage fails").to_vec()
        })
        .collect()
}

fn trees_in(
    stage: &TreeStage,
    given: &Given,
    xs: std::ops::Range<i64>,
    zs: std::ops::Range<i64>,
) -> Vec<Candidate> {
    xs.flat_map(|x| zs.clone().map(move |z| [x, z]))
        .flat_map(|key| {
            let trees = stage.trees_of(&given.context(), key);
            trees.expect("no stage fails").to_vec()
        })
        .collect()
}

fn name_of<'a>(stage: &'a TreeStage, tree: &Candidate) -> &'a str {
    &stage.trees.as_slice()[usize::from(tree.tree)].name
}

/// A candidate as the plan says it, at its column relative to a chunk's corner,
/// which does not overflow at the world's ends.
struct Tried {
    rank: (u64, i64, i64, usize),
    x: i64,
    z: i64,
    ground: i64,
    height: i64,
}

/// Every candidate of the 5×5 chunk columns around `at`, which hold the trees
/// that reach it and all that may beat them.
fn tried_around(def: &WorldGenDef, field: &BiomeField, at: ChunkPos) -> Vec<Tried> {
    let (layout, biomes, trees) = parts(def);
    let stage_seed = named_seed(def.seed, "hive:trees");
    let origin = at.origin();
    let inside = |v: i64| (ChunkPos::MIN..=ChunkPos::MAX).contains(&v);
    let mut tried = Vec::new();
    for (index, tree) in trees.as_slice().iter().enumerate() {
        let tree_seed = named_seed(stage_seed, &tree.name);
        for column_x in at.x() - 2..=at.x() + 2 {
            for column_z in at.z() - 2..=at.z() + 2 {
                if !inside(column_x) || !inside(column_z) {
                    continue;
                }
                for n in 0..64 {
                    let (i, j) = (column_x * 8 + n % 8, column_z * 8 + n / 8);
                    let first = mix(mix(tree_seed ^ i.cast_unsigned()) ^ j.cast_unsigned());
                    let second = mix(first);
                    let x = i * 4 + i64::from((second & 3) as u8);
                    let z = j * 4 + i64::from(((second >> 2) & 3) as u8);
                    let Spot {
                        height: ground,
                        biome,
                        ..
                    } = field.at(x, z);
                    let biome = &biomes.as_slice()[biome];
                    let density: f64 = tree
                        .grows
                        .iter()
                        .filter(|(name, _)| *name == biome.name)
                        .map(|&(_, density)| f64::from(density))
                        .sum();
                    let surface = biome.top(ground).0;
                    let stands = surface != BlockId::AIR
                        && (tree.on.is_empty() || tree.on.contains(&surface));
                    let draw = (first >> 11) as f64 / 9_007_199_254_740_992.0;
                    if draw >= density * f64::from(layout.trees) / 64.0 || !stands {
                        continue;
                    }
                    let [low, high] = tree.height;
                    let heights = u64::from(high - low + 1);
                    tried.push(Tried {
                        rank: (mix(second), x, z, index),
                        x: x - origin.x,
                        z: z - origin.z,
                        ground,
                        height: i64::from(low) + ((second >> 8) % heights) as i64,
                    });
                }
            }
        }
    }
    tried
}

/// Whether a crown has a leaf, as the plan says it: `dx`, `dz` from a trunk of
/// `trunk` blocks and `up` blocks above the surface block under it.
fn covers_as_planned(crown: Crown, trunk: i64, dx: i64, up: i64, dz: i64) -> bool {
    let flat = dx * dx + dz * dz;
    match crown.shape {
        CrownShape::Ball { radius } => {
            let r = i64::from(radius);
            flat + (up - trunk) * (up - trunk) <= r * r + r / 2
        }
        CrownShape::Cone { radius, height } => (0..=i64::from(height)).any(|k| {
            let mut w = i64::from(radius) * k / i64::from(height);
            if k % 2 == 0 && w > 1 {
                w -= 1;
            }
            up == trunk + 1 - k && flat <= w * w + w / 2
        }),
    }
}

/// The chunk written one block at a time from every tree there is around it,
/// each worked out here from the definition as the plan says it, with none of
/// the stage's cells, stores or shortcuts.
fn block_by_block(def: &WorldGenDef, at: ChunkPos) -> ChunkBlocks {
    let (layout, biomes, trees) = parts(def);
    let field = BiomeField::new(named_seed(def.seed, "hive:biomes"), layout, &biomes);
    let land = Generator::new(&definition_of(
        def.seed,
        layout,
        biomes.as_slice().to_vec(),
        Vec::new(),
    ));
    let mut out = generate(&land, at);
    let tried = tried_around(def, &field, at);

    let mut trees_here: Vec<&Tried> = tried
        .iter()
        .filter(|c| {
            !tried.iter().any(|o| {
                let near = trees.as_slice()[c.rank.3]
                    .spacing
                    .max(trees.as_slice()[o.rank.3].spacing);
                let (dx, dz) = (o.x - c.x, o.z - c.z);
                o.rank < c.rank && dx * dx + dz * dz < i64::from(near) * i64::from(near)
            })
        })
        .collect();
    trees_here.sort_by_key(|c| c.rank);

    for (local, _) in ChunkBlocks::new().blocks() {
        if out.get(local) != BlockId::AIR {
            continue;
        }
        let block = at.block(local);
        let (x, z) = (i64::from(local.x()), i64::from(local.z()));
        let height = field.at(block.x, block.z).height;
        if block.y <= height {
            continue;
        }
        let trunk = trees_here.iter().find(|t| {
            let up = block.y.saturating_sub(t.ground);
            (t.x, t.z) == (x, z) && (1..=t.height).contains(&up)
        });
        if let Some(t) = trunk {
            out.set(local, trees.as_slice()[t.rank.3].trunk);
            continue;
        }
        let leaves = trees_here.iter().find_map(|t| {
            let crown = trees.as_slice()[t.rank.3].crown?;
            let up = block.y.saturating_sub(t.ground);
            // Far above, where the squares would overflow.
            (up.abs() < 1000 && covers_as_planned(crown, t.height, x - t.x, up, z - t.z))
                .then_some(crown.leaves)
        });
        if let Some(leaves) = leaves {
            out.set(local, leaves);
        }
    }
    out.compact();
    out
}

/// The chunks of the tests of the three kinds: columns that hold every kind,
/// at the heights of their grounds.
fn view() -> Vec<ChunkPos> {
    box_of(-3..4, 1..6, -3..4)
}

/// The blocks of `chunks` that say which kind stands there.
fn kinds_in(chunks: &BTreeMap<ChunkPos, ChunkBlocks>) -> BTreeSet<BlockId> {
    let [.., wood, leaves, needles, cactus] = blocks();
    chunks
        .values()
        .flat_map(|chunk| chunk.blocks().map(|(_, id)| id))
        .filter(|id| [wood, leaves, needles, cactus].contains(id))
        .collect()
}

#[test]
fn every_order_and_generator_gives_the_same_chunks() {
    let def = definition();
    let mut order = view();
    // Nearest the centre first, as streaming asks for them.
    order.sort_by_key(|p| {
        let (y, x, z) = (p.y() - 3, p.x(), p.z());
        (x * x + y * y + z * z, x, y, z)
    });
    let streamed = generate_all(&Generator::new(&def), &order);
    let [.., wood, leaves, needles, cactus] = blocks();
    assert_eq!(
        kinds_in(&streamed),
        BTreeSet::from([wood, leaves, needles, cactus])
    );

    let reversed: Vec<_> = order.iter().rev().copied().collect();
    assert!(generate_all(&Generator::new(&def), &reversed) == streamed);

    let shared = Generator::new(&def);
    let from_threads: BTreeMap<ChunkPos, ChunkBlocks> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..4)
            .map(|t| {
                let (shared, order) = (&shared, &order);
                scope.spawn(move || {
                    order
                        .iter()
                        .skip(t)
                        .step_by(4)
                        .map(|&at| (at, generate(shared, at)))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        threads
            .into_iter()
            .flat_map(|t| t.join().expect("no panic"))
            .collect()
    });
    assert!(from_threads == streamed);

    for &at in &order {
        let alone = generate(&Generator::new(&def), at);
        assert!(alone == streamed[&at], "{at:?}");
    }
}

#[test]
fn the_chunks_are_those_written_block_by_block() {
    let def = definition();
    let generator = Generator::new(&def);
    let mut grown = BTreeSet::new();
    for at in box_of(-2..2, 1..6, -2..2) {
        let got = generate(&generator, at);
        assert!(got == block_by_block(&def, at), "{at:?}");
        grown.extend(kinds_in(&BTreeMap::from([(at, got)])));
    }
    assert!(grown.len() >= 3, "{grown:?}");
}

#[test]
fn no_two_trees_are_nearer_than_their_spacing() {
    let (stage, given) = stage(&definition());
    let spacing = |c: &Candidate| i64::from(stage.trees.as_slice()[usize::from(c.tree)].spacing);
    let near = |a: &Candidate, b: &Candidate| {
        let reach = spacing(a).max(spacing(b));
        (a.x - b.x) * (a.x - b.x) + (a.z - b.z) * (a.z - b.z) < reach * reach
    };
    let candidates = candidates_in(&stage, &given, -5..6, -5..6);
    let trees = trees_in(&stage, &given, -4..5, -4..5);
    assert!(trees.len() > 100, "{}", trees.len());
    for (i, a) in trees.iter().enumerate() {
        for b in &trees[..i] {
            assert!(!near(a, b), "{a:?} {b:?}");
        }
    }
    let kept: BTreeSet<_> = trees.iter().map(Candidate::rank).collect();
    let mut gave_way = 0;
    for c in candidates_in(&stage, &given, -4..5, -4..5) {
        if kept.contains(&c.rank()) {
            continue;
        }
        gave_way += 1;
        assert!(
            candidates
                .iter()
                .any(|o| o.rank() < c.rank() && near(o, &c)),
            "{c:?} gave way to nothing"
        );
    }
    assert!(gave_way > 100, "{gave_way}");
}

#[test]
fn trees_stand_only_on_their_surfaces_and_in_their_biomes() {
    let def = definition();
    let (stage, given) = stage(&def);
    let (_, biomes, _) = parts(&def);
    let generator = Generator::new(&def);
    let chunks = generate_all(&generator, &box_of(-3..3, 1..9, -3..3));
    let mut found = BTreeSet::new();
    for tree in trees_in(&stage, &given, -3..3, -3..3) {
        let kind = &stage.trees.as_slice()[usize::from(tree.tree)];
        let ground = generator.ground(tree.x, tree.z).expect("biomes");
        assert_eq!(ground.height, i64::from(tree.ground));
        let biome = &biomes.as_slice()[ground.biome.expect("a biome")];
        assert!(
            kind.grows.iter().any(|(name, _)| *name == biome.name),
            "{} in {}",
            kind.name,
            biome.name
        );
        let block = |y| block_at(&chunks, WorldPos::new(tree.x, y, tree.z)).expect("generated");
        let surface = block(ground.height);
        assert!(kind.on.contains(&surface), "{} on {surface:?}", kind.name);
        for y in 1..=i64::from(tree.height) {
            assert_eq!(block(ground.height + y), kind.trunk);
        }
        let [low, high] = kind.height;
        assert!((low..=high).contains(&tree.height));
        found.insert(kind.name.clone());
    }
    assert_eq!(found.len(), 3, "{found:?}");
}

#[test]
fn more_density_and_a_higher_factor_grow_more_trees() {
    let count = |density: f32, factor: f32| {
        let mut list = kinds();
        for tree in &mut list {
            for (_, d) in &mut tree.grows {
                *d = density;
            }
        }
        let layout = BiomeLayout {
            trees: factor,
            ..LAYOUT
        };
        let (stage, given) = stage(&definition_of(SEED, layout, table(), list));
        trees_in(&stage, &given, -4..4, -4..4).len()
    };
    let by_density = [count(1.0, 1.0), count(4.0, 1.0), count(16.0, 1.0)];
    assert!(by_density.is_sorted_by(|a, b| a < b), "{by_density:?}");
    let by_factor = [count(4.0, 0.25), count(4.0, 1.0), count(4.0, 4.0)];
    assert!(by_factor.is_sorted_by(|a, b| a < b), "{by_factor:?}");
}

#[test]
fn no_block_of_the_land_is_replaced() {
    let (layout, biomes, trees) = parts(&definition());
    let land = Generator::new(&definition_of(
        SEED,
        layout,
        biomes.as_slice().to_vec(),
        Vec::new(),
    ));
    let generator = Generator::new(&definition());
    let tree_blocks: BTreeSet<_> = trees
        .as_slice()
        .iter()
        .flat_map(|t| [Some(t.trunk), t.crown.map(|c| c.leaves)])
        .flatten()
        .collect();
    let mut added = 0;
    for at in view() {
        let (without, with) = (generate(&land, at), generate(&generator, at));
        for (local, id) in with.blocks() {
            let was = without.get(local);
            if was == id {
                continue;
            }
            assert_eq!(was, BlockId::AIR, "{at:?} {local:?}");
            assert!(tree_blocks.contains(&id));
            let block = at.block(local);
            assert!(block.y > land.ground(block.x, block.z).expect("biomes").height);
            added += 1;
        }
    }
    assert!(added > 1000, "{added}");
}

#[test]
fn a_crown_below_its_trunk_s_base_over_a_cliff_is_whole() {
    let [grass, dirt, .., wood, _, needles, _] = blocks();
    // Short and tall hills: steps of many blocks within a crown's reach.
    let mut cliffs = biome("test:cliffs", [0.5, 0.5], (40.0, 60.0, 30.0), [grass, dirt]);
    cliffs.land.octaves = 2;
    let pine = tree(
        "test:pine",
        wood,
        [4, 4],
        Some(Crown {
            leaves: needles,
            shape: CrownShape::Cone {
                radius: 8,
                height: 30,
            },
        }),
        20,
        &[],
        &[("test:cliffs", 2.0)],
    );
    let def = definition_of(SEED, LAYOUT, vec![cliffs], vec![pine]);
    let (stage, given) = stage(&def);
    let generator = Generator::new(&def);
    let chunks = generate_all(&generator, &box_of(-3..3, -2..5, -3..3));
    let crown = stage.trees.as_slice()[0].crown.expect("a crown");
    let mut below = 0;
    // Trees whose whole reach is inside the chunks generated.
    for tree in trees_in(&stage, &given, -2..2, -2..2) {
        let trunk = i64::from(tree.height);
        for up in crown.layers(trunk).0..=0 {
            for dx in -8..=8 {
                for dz in -8..=8 {
                    if !crown.covers(dx, up, dz, trunk) {
                        continue;
                    }
                    let at = WorldPos::new(tree.x + dx, i64::from(tree.ground) + up, tree.z + dz);
                    if at.y <= generator.ground(at.x, at.z).expect("biomes").height {
                        continue;
                    }
                    assert_eq!(block_at(&chunks, at), Some(needles), "{at:?}");
                    below += 1;
                }
            }
        }
    }
    assert!(below > 100, "{below}");
}

#[test]
fn a_new_kind_of_tree_changes_nothing_beyond_its_reach_and_spacing() {
    let [grass, .., cactus] = blocks();
    let old = definition();
    // Its name sorts first, so it takes the first index.
    let mut list = kinds();
    list.push(tree(
        "test:a",
        cactus,
        [3, 3],
        Some(Crown {
            leaves: cactus,
            shape: CrownShape::Ball { radius: 2 },
        }),
        6,
        &[grass],
        &[("test:forest", 1.0)],
    ));
    let new = definition_of(SEED, LAYOUT, table(), list);
    let (old_stage, given) = stage(&old);
    let (new_stage, _) = stage(&new);
    let new_places: Vec<[i64; 2]> = candidates_in(&new_stage, &given, -5..5, -5..5)
        .into_iter()
        .filter(|c| name_of(&new_stage, c) == "test:a")
        .map(|c| [c.x, c.z])
        .collect();
    assert!(!new_places.is_empty());
    let squared_to_new = |x: i64, z: i64| {
        new_places
            .iter()
            .map(|&[nx, nz]| (nx - x) * (nx - x) + (nz - z) * (nz - z))
            .min()
            .expect("some")
    };
    let named = |stage: &TreeStage| -> BTreeSet<(i64, i64, String)> {
        trees_in(stage, &given, -4..4, -4..4)
            .iter()
            .filter(|c| name_of(stage, c) != "test:a")
            .map(|c| (c.x, c.z, name_of(stage, c).to_owned()))
            .collect()
    };
    let (before, after) = (named(&old_stage), named(&new_stage));
    assert!(after.is_subset(&before));
    let removed: Vec<_> = before.difference(&after).collect();
    assert!(!removed.is_empty());
    // The largest spacing of all is the new one's.
    for (x, z, _) in removed {
        assert!(squared_to_new(*x, *z) < 36, "{x} {z}");
    }
    // Blocks change only within the spacing and an old crown's radius, 3, or
    // the new crown's, 2, of a place of the new kind.
    let (old_world, new_world) = (Generator::new(&old), Generator::new(&new));
    let mut changed = 0;
    for at in box_of(-3..3, 1..6, -3..3) {
        let (a, b) = (generate(&old_world, at), generate(&new_world, at));
        for (local, id) in a.blocks() {
            if b.get(local) != id {
                let block = at.block(local);
                // 5 blocks of spacing and a crown of 3, in squares: the corner
                // of a square of side 3.
                assert!(squared_to_new(block.x, block.z) <= 100, "{block:?}");
                changed += 1;
            }
        }
    }
    assert!(changed > 0);
}

#[test]
fn settings_out_of_range_are_clamped_and_unknown_biomes_left_out() {
    let [grass, dirt, stone, .., wood, leaves, _, _] = blocks();
    let biomes = Biomes::new(table());
    let cone = |radius, height| {
        Some(Crown {
            leaves,
            shape: CrownShape::Cone { radius, height },
        })
    };
    let ball = |radius| {
        Some(Crown {
            leaves,
            shape: CrownShape::Ball { radius },
        })
    };
    let trees = Trees::new(
        vec![
            tree(
                "test:b",
                wood,
                [0, 200],
                cone(0, 0),
                0,
                &[stone, grass, dirt, grass],
                &[
                    ("test:plains", f32::NAN),
                    ("test:plains", 40.0),
                    ("test:plains", 30.0),
                    ("test:nowhere", 3.0),
                    ("test:forest", 100.0),
                    ("test:desert", -1.0),
                    ("test:tundra", 0.0),
                ],
            ),
            tree(
                "test:a",
                wood,
                [9, 3],
                ball(99),
                200,
                &[],
                &[("test:plains", 1.0)],
            ),
            tree(
                "test:c",
                wood,
                [3, 3],
                cone(99, 99),
                3,
                &[],
                &[("test:nowhere", 1.0)],
            ),
            tree("test:d", wood, [3, 3], None, 3, &[], &[]),
        ],
        &biomes,
    );
    let expected = [
        tree(
            "test:a",
            wood,
            [9, 9],
            ball(16),
            32,
            &[],
            &[("test:plains", 1.0)],
        ),
        tree(
            "test:b",
            wood,
            [1, 64],
            cone(1, 1),
            1,
            &[grass, dirt, stone],
            &[("test:forest", 64.0), ("test:plains", 64.0)],
        ),
    ];
    assert_eq!(trees.as_slice(), expected);
    let big = Trees::new(
        vec![tree(
            "test:c",
            wood,
            [3, 3],
            cone(99, 99),
            3,
            &[],
            &[("test:plains", 1.0)],
        )],
        &biomes,
    );
    assert_eq!(big.as_slice()[0].crown, cone(16, 64));
    // Sums do not depend on the order given.
    let sum = |densities: [f32; 3]| {
        let grows: Vec<_> = densities.iter().map(|&d| ("test:plains", d)).collect();
        Trees::new(
            vec![tree("test:a", wood, [1, 1], None, 1, &[], &grows)],
            &biomes,
        )
    };
    assert_eq!(sum([0.1, 0.2, 0.3]), sum([0.3, 0.2, 0.1]));
    assert_eq!(sum([0.1, 0.2, 0.3]), sum([0.2, 0.3, 0.1]));
}

#[test]
fn the_factor_of_the_layout_is_clamped_and_lands_without_trees_are_one() {
    let with = |factor, trees: Vec<Tree>| {
        let layout = BiomeLayout {
            trees: factor,
            ..LAYOUT
        };
        definition_of(SEED, layout, table(), trees).clamped()
    };
    let factor = |def: &WorldGenDef| parts(def).0.trees.to_bits();
    assert_eq!(factor(&with(9.0, kinds())), 4.0_f32.to_bits());
    let none = with(1.0, Vec::new());
    assert_eq!(factor(&none), 0.0_f32.to_bits());
    for f in [0.0, -0.0, -1.0, f32::NAN] {
        let def = with(f, kinds());
        assert_eq!(def, none, "{f}");
        assert_eq!(factor(&def), 0.0_f32.to_bits(), "{f}");
        let (mut a, mut b) = (Vec::new(), Vec::new());
        def.encode(&mut a);
        none.encode(&mut b);
        assert_eq!(a, b, "{f}");
    }
    // Trees that grow in no biome of the world are none either.
    let [.., wood, _, _, _] = blocks();
    let nowhere = tree(
        "test:a",
        wood,
        [3, 3],
        None,
        3,
        &[],
        &[("test:nowhere", 9.0)],
    );
    assert_eq!(with(1.0, vec![nowhere]), none);

    let land = Generator::new(&none);
    let off = Generator::new(&with(0.0, kinds()));
    for at in view() {
        assert!(generate(&land, at) == generate(&off, at), "{at:?}");
    }
    // No tree stage, so nothing of trees is kept.
    assert_eq!(off.tree_stores().candidates.len(), 0);
}

#[test]
#[should_panic(expected = "two trees are named")]
fn a_repeated_tree_panics() {
    let mut list = kinds();
    list.push(list[0].clone());
    Trees::new(list, &Biomes::new(table()));
}

#[test]
#[should_panic(expected = "at most 256")]
fn too_many_trees_panic() {
    Trees::new(vec![kinds().remove(0); 257], &Biomes::new(table()));
}

#[test]
#[should_panic(expected = "more than 16 surfaces")]
fn too_many_surfaces_panic() {
    let mut list = kinds();
    list[0].on = vec![BlockId::AIR; 17];
    Trees::new(list, &Biomes::new(table()));
}

#[test]
#[should_panic(expected = "64 biomes")]
fn too_many_biomes_of_a_tree_panic() {
    let mut list = kinds();
    list[0].grows = vec![("test:plains".to_owned(), 1.0); 65];
    Trees::new(list, &Biomes::new(table()));
}

#[test]
fn the_ends_of_the_world_do_not_overflow() {
    let (mut plains, dense) = (table(), kinds());
    plains.truncate(1);
    let mut list = dense;
    for tree in &mut list {
        tree.on = Vec::new();
        tree.grows = vec![("test:plains".to_owned(), 20.0)];
    }
    let def = definition_of(SEED, LAYOUT, plains, list);
    let generator = Generator::new(&def);
    let (min, max) = (ChunkPos::MIN, ChunkPos::MAX);
    let mut grown = 0;
    for x in [min, max] {
        for z in [min, max] {
            for y in [min, 1, 2, max] {
                let at = pos(x, y, z);
                let got = generate(&generator, at);
                assert!(got == block_by_block(&def, at), "{at:?}");
                grown += kinds_in(&BTreeMap::from([(at, got)])).len();
            }
        }
    }
    assert!(grown > 0);
}

#[test]
fn a_definition_with_trees_survives_its_bytes() {
    let [.., wood, leaves, _, _] = blocks();
    let mut many = kinds();
    for i in 0..250 {
        many.push(tree(
            &format!("test:n{i}"),
            wood,
            [1, 64],
            Some(Crown {
                leaves,
                shape: CrownShape::Ball { radius: 16 },
            }),
            32,
            &[wood, leaves],
            &[("test:plains", 0.5), ("test:forest", 64.0)],
        ));
    }
    let odd = BiomeLayout {
        trees: 2.5,
        ..LAYOUT
    };
    for def in [definition(), definition_of(u64::MAX, odd, table(), many)] {
        let mut bytes = Vec::new();
        def.encode(&mut bytes);
        bytes.push(0xBB);
        let mut rest = bytes.as_slice();
        assert_eq!(WorldGenDef::decode(&mut rest), def);
        assert_eq!(rest, [0xBB]);
    }
}

#[test]
fn chunks_are_equal_when_the_stores_are_full() {
    let def = definition();
    let chunks = view();
    let full = generate_all(&Generator::new(&def), &chunks);
    for (columns, candidates) in [(3, usize::MAX), (usize::MAX, 40), (1, 1)] {
        let small = Generator::with_tree_limits(&def, columns, candidates);
        assert!(
            generate_all(&small, &chunks) == full,
            "{columns} {candidates}"
        );
        for store in [&small.tree_stores().candidates, &small.tree_stores().trees] {
            assert!(store.len() <= columns, "{}", store.len());
            assert!(store.entries() <= candidates || store.len() == 1);
        }
    }
}

#[test]
fn a_chunk_keeps_the_heights_of_its_own_column_only() {
    let generator = Generator::new(&definition());
    generate(&generator, pos(0, 2, 0));
    // The candidates of the columns around it are searched without keeping
    // their heights.
    assert_eq!(generator.kept_columns(), 1);
    assert_eq!(generator.tree_stores().candidates.len(), 25);
    assert_eq!(generator.tree_stores().trees.len(), 9);
    generator.forget_columns();
    assert_eq!(generator.kept_columns(), 0);
    assert_eq!(generator.tree_stores().candidates.len(), 0);
    assert_eq!(generator.tree_stores().trees.len(), 0);
}

#[test]
fn no_tree_stands_on_a_surface_of_air() {
    let [.., wood, _, _, _] = blocks();
    let mut hollow = biome(
        "test:a",
        [0.5, 0.5],
        (40.0, 10.0, 100.0),
        [BlockId::AIR, BlockId::AIR],
    );
    hollow.land.soil_depth = 0;
    let anywhere = tree("test:a", wood, [3, 3], None, 1, &[], &[("test:a", 64.0)]);
    let def = definition_of(SEED, LAYOUT, vec![hollow], vec![anywhere]);
    let (stage, given) = stage(&def);
    assert!(candidates_in(&stage, &given, -2..2, -2..2).is_empty());
    let generator = Generator::new(&def);
    for at in box_of(0..2, 0..3, 0..2) {
        let chunk = generate(&generator, at);
        assert!(chunk.blocks().all(|(_, id)| id != wood));
    }
}

#[test]
fn stages_before_and_after_the_trees_see_what_they_should() {
    let [_, _, _, sand, _, _, wood, leaves, needles, cactus] = blocks();
    let of_trees = [wood, leaves, needles, cactus];
    let def = definition();
    let chunks = view();
    let (layout, biomes, _) = parts(&def);
    let biomes = biomes.as_slice().to_vec();
    let land = generate_all(
        &Generator::new(&definition_of(SEED, layout, biomes, Vec::new())),
        &chunks,
    );
    let plain = generate_all(&Generator::new(&def), &chunks);

    // Each logs what it finds. The first fills a layer of the air with sand.
    let seen = Arc::new(Mutex::new([BTreeMap::new(), BTreeMap::new()]));
    let in_layer = |local: LocalPos| local.y() == 9;
    let logs = |which: usize, writes: bool| {
        let seen = Arc::clone(&seen);
        move |context: &StageContext<'_>, blocks: &mut ChunkBlocks| {
            let mut found = blocks.clone();
            found.compact();
            seen.lock().unwrap()[which].insert(context.position(), found.clone());
            for (local, id) in found.blocks() {
                if writes && id == BlockId::AIR && in_layer(local) {
                    blocks.set(local, sand);
                }
            }
            Ok(())
        }
    };
    let generator = Generator::with_game_stages(
        &def,
        vec![Box::new(Scripted("test:before", logs(0, true)))],
        vec![Box::new(Scripted("test:after", logs(1, false)))],
    );
    let made = generate_all(&generator, &chunks);
    let [before, after] = &*seen.lock().unwrap();
    assert!(*before == land, "before the trees there is the land alone");
    assert!(*after == made, "after them, all there is");

    // The trees stand where they did, and give way to what was there.
    let mut replaced = 0;
    for &at in &chunks {
        for (local, id) in made[&at].blocks() {
            let (land, plain) = (land[&at].get(local), plain[&at].get(local));
            if in_layer(local) && land == BlockId::AIR {
                assert_eq!(id, sand, "{at:?} {local:?}");
                replaced += usize::from(of_trees.contains(&plain));
            } else {
                assert_eq!(id, plain, "{at:?} {local:?}");
            }
        }
    }
    assert!(replaced > 0);
}
