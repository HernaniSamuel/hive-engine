//! Trees (ADRs 0051 and 0052): what a game says of them, and the stage
//! `hive:trees`, which grows them whole across the borders of chunks.
//!
//! A tree starts at a block column, drawn from the world's seed, its name and
//! the column alone, and reaches at most [`MAX_RADIUS`] columns from there. A
//! chunk looks for every start whose reach touches it, its neighbours'
//! included, and writes only what falls inside itself, so no chunk waits for
//! another and every order gives the same blocks.
//!
//! The work is done by chunk column, in two steps that are kept for the
//! chunks around: the *candidates* of a column, the places a tree is tried,
//! and its *trees*, the candidates that no stronger one near beats.

use std::sync::Arc;

use hive_world::{BlockId, CHUNK_SIZE, ChunkBlocks, ChunkPos, LocalPos};

use crate::biomes::{BiomeField, Biomes, ground_bounds, kept};
use crate::columns::{Column, Columns, Store};
use crate::generator::take;
use crate::seed::{self, mix};
use crate::stage::{Stage, StageContext};
use crate::terrain::clamp;

/// The most trees of a world (ADR 0052).
const MAX_TREES: usize = 256;
/// The most surfaces a tree names (ADR 0052).
const MAX_SURFACES: usize = 16;
/// The most biomes a tree names (ADR 0052).
const MAX_GROWTHS: usize = 64;
/// The most blocks of a trunk, and of a cone's layers (the plan of M21).
const MAX_HEIGHT: u8 = 64;
/// The widest a crown is from its trunk, in columns. Half a chunk, so that the
/// trees of the 3×3 chunk columns around a chunk are all that reach it.
const MAX_RADIUS: u8 = 16;
/// The most blocks between trunks. A chunk's side, so that the candidates of
/// the 3×3 chunk columns around one are all that can beat its trees.
const MAX_SPACING: u8 = 32;
/// The most candidates tried in the ground of a chunk for one kind of tree.
const MAX_DENSITY: f32 = 64.0;

/// Columns on a side of a cell. A kind of tree has one candidate to try in each
/// cell, so 4×4 gives 64 in the ground of a chunk, which [`MAX_DENSITY`] counts
/// to.
const CELL: i64 = 4;
/// Cells on a side of a chunk column.
const CELLS: i64 = CHUNK_SIZE as i64 / CELL;
/// Cells on a side of the 3×3 chunk columns that candidates are searched in.
const GRID: i64 = 3 * CELLS;

/// The most chunk columns each store of the tree stage keeps (the plan of
/// M21): view distance 16 needs some 1400.
const STORED_COLUMNS: usize = 2048;
/// The most candidates each keeps, about 8 MB at 32 bytes each.
const STORED_CANDIDATES: usize = 262_144;

/// One kind of tree (ADR 0052). [`Trees::new`] clamps what is out of range.
#[derive(Debug, Clone, PartialEq)]
pub struct Tree {
    /// Its `namespace:name`, which orders the trees and seeds their places, so
    /// that renaming one moves it. The caller checks it.
    pub name: String,
    /// The block of the trunk.
    pub trunk: BlockId,
    /// The lowest and highest trunk, in blocks, 1..=64; a highest below the
    /// lowest is the lowest.
    pub height: [u8; 2],
    /// The leaves around the top, if any.
    pub crown: Option<Crown>,
    /// The blocks to any other trunk, 1..=32: no other tree's trunk is nearer,
    /// horizontally, than the larger of the two spacings.
    pub spacing: u8,
    /// The surface blocks it stands on, at most 16; empty: any but air.
    pub on: Vec<BlockId>,
    /// The biomes it grows in, each by name with a density: the candidates
    /// tried in the ground of a chunk, 0..=64. At most 64.
    pub grows: Vec<(String, f32)>,
}

/// The leaves of a [`Tree`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Crown {
    /// The block of the leaves.
    pub leaves: BlockId,
    /// Their shape.
    pub shape: CrownShape,
}

/// The shape of a [`Crown`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrownShape {
    /// A ball centred on the trunk's top block.
    Ball {
        /// Its radius in blocks, 1..=16.
        radius: u8,
    },
    /// A cone that ends one block above the trunk, its layers narrower
    /// upwards.
    Cone {
        /// The radius its layers widen to downwards, in blocks, 1..=16. Layer
        /// `k`, counted down from 0 just above the trunk to `height`, has
        /// radius `radius * k / height`, rounded down, and one block less where
        /// `k` is even and that is above 1. So with an even `height` and a
        /// `radius` above 1, the widest layer is `radius - 1`.
        radius: u8,
        /// The blocks from its lowest layer up to the one above the trunk,
        /// 1..=64.
        height: u8,
    },
}

/// The bytes that say which crown follows.
const NO_CROWN: u8 = 0;
const BALL: u8 = 1;
const CONE: u8 = 2;

impl Crown {
    /// The columns it reaches from its trunk.
    fn radius(self) -> u8 {
        match self.shape {
            CrownShape::Ball { radius } | CrownShape::Cone { radius, .. } => radius,
        }
    }

    /// The lowest and highest blocks it covers, counted up from the surface
    /// block under a trunk of `trunk` blocks.
    fn layers(self, trunk: i64) -> (i64, i64) {
        match self.shape {
            CrownShape::Ball { radius } => {
                let radius = i64::from(radius);
                (trunk - radius, trunk + radius)
            }
            CrownShape::Cone { height, .. } => (trunk + 1 - i64::from(height), trunk + 1),
        }
    }

    /// Whether it has a leaf `dx`, `dz` columns from a trunk of `trunk`
    /// blocks, `up` blocks above the surface block under it.
    fn covers(self, dx: i64, up: i64, dz: i64, trunk: i64) -> bool {
        let flat = dx * dx + dz * dz;
        match self.shape {
            CrownShape::Ball { radius } => {
                let r = i64::from(radius);
                let dy = up - trunk;
                flat + dy * dy <= r * r + r / 2
            }
            CrownShape::Cone { radius, height } => {
                // Layer 0 is the block above the trunk.
                let k = trunk + 1 - up;
                if !(0..=i64::from(height)).contains(&k) {
                    return false;
                }
                let mut w = i64::from(radius) * k / i64::from(height);
                if k % 2 == 0 && w > 1 {
                    w -= 1;
                }
                flat <= w * w + w / 2
            }
        }
    }
}

impl Tree {
    fn clamped(mut self, biomes: &Biomes) -> Self {
        let [low, high] = self.height.map(|h| h.clamp(1, MAX_HEIGHT));
        self.height = [low, high.max(low)];
        self.spacing = self.spacing.clamp(1, MAX_SPACING);
        self.crown = self.crown.map(|crown| {
            let radius = |r: u8| r.clamp(1, MAX_RADIUS);
            let shape = match crown.shape {
                CrownShape::Ball { radius: r } => CrownShape::Ball { radius: radius(r) },
                CrownShape::Cone { radius: r, height } => CrownShape::Cone {
                    radius: radius(r),
                    height: height.clamp(1, MAX_HEIGHT),
                },
            };
            Crown { shape, ..crown }
        });
        self.on.sort_unstable();
        self.on.dedup();

        let mut grows = self.grows;
        for (_, density) in &mut grows {
            *density = clamp(*density, 0.0, MAX_DENSITY);
        }
        // By density too, so that a sum does not depend on the order given.
        grows.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        let mut merged: Vec<(String, f32)> = Vec::with_capacity(grows.len());
        for (biome, density) in grows {
            match merged.last_mut() {
                Some(last) if last.0 == biome => last.1 = (last.1 + density).min(MAX_DENSITY),
                _ => merged.push((biome, density)),
            }
        }
        merged.retain(|(biome, density)| *density > 0.0 && index_of(biomes, biome).is_some());
        self.grows = merged;
        self
    }
}

/// The index of the biome called `name` in `biomes`, which are sorted by name.
fn index_of(biomes: &Biomes, name: &str) -> Option<usize> {
    biomes
        .as_slice()
        .binary_search_by(|biome| biome.name.as_str().cmp(name))
        .ok()
}

/// The trees of a world, sorted by name, so that the order they were given in
/// changes nothing. Empty by default: no tree grows. Cheap to clone.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Trees(Arc<[Tree]>);

impl Trees {
    /// The trees with every setting brought into its range, a NaN density
    /// becoming 0, sorted by name. Each one's surfaces are sorted by id,
    /// without repeats; its biomes are sorted by name, the densities of one
    /// added up and clamped. Biomes that `biomes` does not have and densities
    /// of 0 are left out, and so are trees left with no biome.
    ///
    /// # Panics
    ///
    /// If there are more than 256 trees, two of one name, or one names more
    /// than 16 surfaces or 64 biomes, repeats counted: the caller has checked
    /// what a game gave.
    pub fn new(mut trees: Vec<Tree>, biomes: &Biomes) -> Self {
        assert!(
            trees.len() <= MAX_TREES,
            "{} trees: there may be at most {MAX_TREES}",
            trees.len()
        );
        for tree in &trees {
            assert!(
                tree.on.len() <= MAX_SURFACES && tree.grows.len() <= MAX_GROWTHS,
                "the tree {:?} names more than {MAX_SURFACES} surfaces or {MAX_GROWTHS} biomes",
                tree.name
            );
        }
        trees.sort_by(|a, b| a.name.cmp(&b.name));
        if let Some(pair) = trees.windows(2).find(|pair| pair[0].name == pair[1].name) {
            panic!("two trees are named {:?}", pair[0].name);
        }
        let trees: Vec<Tree> = trees
            .into_iter()
            .map(|tree| tree.clamped(biomes))
            .filter(|tree| !tree.grows.is_empty())
            .collect();
        Self(trees.into())
    }

    /// The trees, in the order of their names.
    pub fn as_slice(&self) -> &[Tree] {
        &self.0
    }

    /// Whether there are none.
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Appends the trees to `out`, as [`WorldGenDef::encode`] does.
    ///
    /// [`WorldGenDef::encode`]: crate::WorldGenDef::encode
    pub(crate) fn encode(&self, out: &mut Vec<u8>) {
        // The counts are within their limits, checked by `new`.
        out.extend_from_slice(&(self.0.len() as u16).to_le_bytes());
        let text = |out: &mut Vec<u8>, text: &str| {
            // A name is far shorter than 4 GB.
            out.extend_from_slice(&(text.len() as u32).to_le_bytes());
            out.extend_from_slice(text.as_bytes());
        };
        let block = |out: &mut Vec<u8>, id: BlockId| {
            out.extend_from_slice(&id.to_bits().to_le_bytes());
        };
        for tree in self.0.iter() {
            // Taken apart whole, so that a new setting does not compile until
            // it is encoded.
            let Tree {
                name,
                trunk,
                height,
                crown,
                spacing,
                on,
                grows,
            } = tree;
            text(out, name);
            block(out, *trunk);
            out.extend_from_slice(height);
            match *crown {
                None => out.push(NO_CROWN),
                Some(Crown { leaves, shape }) => {
                    out.push(match shape {
                        CrownShape::Ball { .. } => BALL,
                        CrownShape::Cone { .. } => CONE,
                    });
                    block(out, leaves);
                    match shape {
                        CrownShape::Ball { radius } => out.push(radius),
                        CrownShape::Cone { radius, height } => {
                            out.extend_from_slice(&[radius, height]);
                        }
                    }
                }
            }
            out.push(*spacing);
            out.push(on.len() as u8);
            for &id in on {
                block(out, id);
            }
            out.push(grows.len() as u8);
            for (biome, density) in grows {
                text(out, biome);
                out.extend_from_slice(&density.to_le_bytes());
            }
        }
    }

    /// The trees [`encode`](Self::encode) wrote at the start of `bytes`, which
    /// moves past them; `biomes` are those of the same definition.
    ///
    /// # Panics
    ///
    /// May panic on bytes that `encode` did not write.
    pub(crate) fn decode(bytes: &mut &[u8], biomes: &Biomes) -> Self {
        fn text(bytes: &mut &[u8]) -> String {
            let length = u32::from_le_bytes(take(bytes)) as usize;
            let (text, rest) = bytes.split_at(length);
            *bytes = rest;
            std::str::from_utf8(text)
                .expect("bytes that `encode` wrote")
                .to_owned()
        }
        fn block(bytes: &mut &[u8]) -> BlockId {
            BlockId::from_bits(u16::from_le_bytes(take(bytes)))
        }
        let count = u16::from_le_bytes(take(bytes));
        let trees = (0..count)
            .map(|_| {
                let name = text(bytes);
                let trunk = block(bytes);
                let height = take(bytes);
                let crown = match take(bytes) {
                    [NO_CROWN] => None,
                    [kind] => {
                        let leaves = block(bytes);
                        let shape = match kind {
                            BALL => {
                                let [radius] = take(bytes);
                                CrownShape::Ball { radius }
                            }
                            CONE => {
                                let [radius, height] = take(bytes);
                                CrownShape::Cone { radius, height }
                            }
                            other => panic!("bytes that `encode` wrote: crown {other}"),
                        };
                        Some(Crown { leaves, shape })
                    }
                };
                let [spacing] = take(bytes);
                let [surfaces] = take(bytes);
                let on = (0..surfaces).map(|_| block(bytes)).collect();
                let [growths] = take(bytes);
                let grows = (0..growths)
                    .map(|_| (text(bytes), f32::from_le_bytes(take(bytes))))
                    .collect();
                Tree {
                    name,
                    trunk,
                    height,
                    crown,
                    spacing,
                    on,
                    grows,
                }
            })
            .collect();
        Self::new(trees, biomes)
    }
}

/// A place where a tree of one kind is tried: a candidate, or a tree once it
/// has beaten the others near.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Candidate {
    /// The lowest is the strongest.
    strength: u64,
    /// The column of the trunk.
    x: i64,
    z: i64,
    /// The height of the surface block the trunk stands on.
    ground: i32,
    /// The blocks of the trunk.
    height: u8,
    /// The index of the kind in [`Trees::as_slice`].
    tree: u16,
}

impl Candidate {
    /// Orders candidates from the strongest: a tie in strength goes by x, z
    /// and then the tree's name, which the index follows.
    fn rank(&self) -> (u64, i64, i64, u16) {
        (self.strength, self.x, self.z, self.tree)
    }
}

/// What the tree stage keeps of chunk columns, shared with the generator, which
/// can throw it away.
pub(crate) struct TreeStores {
    pub(crate) candidates: Store<Vec<Candidate>>,
    pub(crate) trees: Store<Vec<Candidate>>,
}

impl TreeStores {
    /// Stores that each keep at most `columns` chunk columns and `candidates`
    /// entries.
    pub(crate) fn new(columns: usize, candidates: usize) -> Self {
        Self {
            candidates: Store::new(columns, candidates),
            trees: Store::new(columns, candidates),
        }
    }

    /// Throws everything kept away.
    pub(crate) fn clear(&self) {
        self.candidates.clear();
        self.trees.clear();
    }
}

impl Default for TreeStores {
    fn default() -> Self {
        Self::new(STORED_COLUMNS, STORED_CANDIDATES)
    }
}

/// What the stage knows of one kind of tree in its world.
struct Kind {
    /// The draw below which a candidate is tried in each biome, by the biome's
    /// index: the density over the 64 cells of a chunk's ground.
    chance: Vec<f64>,
    /// The highest of `chance`.
    most: f64,
}

/// The tree stage.
pub(crate) struct TreeStage {
    /// Not empty.
    trees: Trees,
    /// One per tree, in the same order.
    kinds: Vec<Kind>,
    /// The noise of the biomes stage, whose ground the trees stand on.
    field: Arc<BiomeField>,
    /// The heights and biomes of the chunk columns, shared with the biomes
    /// stage.
    columns: Arc<Columns>,
    stores: Arc<TreeStores>,
    /// No ground is higher than `highest`, and no tree block lies above it by
    /// more than `tallest`, nor at or below `lowest`.
    lowest: i64,
    highest: i64,
    tallest: i64,
    /// The offsets, in cells, of the cells that may hold a candidate nearer
    /// than the largest spacing, nearest first.
    around: Vec<[i64; 2]>,
}

impl TreeStage {
    /// The stage's name, which its seed comes from.
    pub(crate) const NAME: &'static str = "hive:trees";

    /// `trees` must not be empty, and `factor` is a clamped
    /// [`BiomeLayout::trees`](crate::BiomeLayout::trees) above 0. `field` and
    /// `columns` are those of the biomes stage.
    pub(crate) fn new(
        trees: Trees,
        factor: f32,
        field: Arc<BiomeField>,
        columns: Arc<Columns>,
        stores: Arc<TreeStores>,
    ) -> Self {
        let biomes = field.biomes();
        let kinds: Vec<Kind> = trees
            .as_slice()
            .iter()
            .map(|tree| {
                let mut chance = vec![0.0; biomes.as_slice().len()];
                for (name, density) in &tree.grows {
                    if let Some(index) = index_of(biomes, name) {
                        // The 64 cells of a chunk's ground.
                        chance[index] =
                            f64::from(*density) * f64::from(factor) / (CELLS * CELLS) as f64;
                    }
                }
                let most = chance.iter().fold(0.0, |a: f64, &b| a.max(b));
                Kind { chance, most }
            })
            .collect();
        let (lowest, highest) = ground_bounds(biomes, field.sea());
        let mut tallest = 0;
        let mut spacing = 1;
        for tree in trees.as_slice() {
            let trunk = i64::from(tree.height[1]);
            let top = tree.crown.map_or(trunk, |c| c.layers(trunk).1.max(trunk));
            tallest = tallest.max(top);
            spacing = spacing.max(i64::from(tree.spacing));
        }
        // Columns of two cells `n` apart differ by at least `n * CELL - (CELL - 1)`.
        let gap = |n: i64| (n.abs() * CELL - (CELL - 1)).max(0);
        let reach = (spacing - 1 + CELL - 1) / CELL;
        let mut around: Vec<[i64; 2]> = (-reach..=reach)
            .flat_map(|x| (-reach..=reach).map(move |z| [x, z]))
            .filter(|&[x, z]| gap(x) * gap(x) + gap(z) * gap(z) < spacing * spacing)
            .collect();
        around.sort_unstable_by_key(|&[x, z]| (gap(x) * gap(x) + gap(z) * gap(z), x * x + z * z));
        Self {
            trees,
            kinds,
            field,
            columns,
            stores,
            lowest,
            highest,
            tallest,
            around,
        }
    }

    /// The candidates of the chunk column `key`, in the world in which this
    /// stage has the seed `stage_seed`.
    fn candidates(&self, stage_seed: u64, key: [i64; 2]) -> Arc<Vec<Candidate>> {
        self.stores.candidates.get_or_make(key, || {
            let [cx, cz] = key;
            // Within the world, as `key` is.
            let (origin_x, origin_z) = (cx * 32, cz * 32);
            // The heights if they are kept: a column at the edge of the search
            // is not kept here, so that it pushes out no heights that the
            // view needs.
            let stored = self.columns.get(key);
            let mut worked_out = [None; (CHUNK_SIZE * CHUNK_SIZE) as usize];
            let mut ground = |x: u8, z: u8| -> (i32, u8, bool) {
                if let Some(column) = &stored {
                    return (column.height(x, z), column.biome(x, z), column.beach(x, z));
                }
                let slot = &mut worked_out[usize::from(z) * 32 + usize::from(x)];
                *slot.get_or_insert_with(|| {
                    kept(
                        self.field
                            .at(origin_x + i64::from(x), origin_z + i64::from(z)),
                    )
                })
            };
            let mut found = Vec::new();
            for (index, (tree, kind)) in self.trees.as_slice().iter().zip(&self.kinds).enumerate() {
                if kind.most <= 0.0 {
                    continue;
                }
                let tree_seed = seed::stage_seed(stage_seed, &tree.name);
                let [low, high] = tree.height;
                let heights = u64::from(high - low) + 1;
                for cell in 0..CELLS * CELLS {
                    let (cell_x, cell_z) = (cell % CELLS, cell / CELLS);
                    let (i, j) = (cx * CELLS + cell_x, cz * CELLS + cell_z);
                    let first = mix(mix(tree_seed ^ i.cast_unsigned()) ^ j.cast_unsigned());
                    // The top 53 bits, an exact number in 0..1.
                    let draw = (first >> 11) as f64 * (1.0 / (1_u64 << 53) as f64);
                    if draw >= kind.most {
                        continue;
                    }
                    let second = mix(first);
                    // Both below 32.
                    let x = (cell_x * CELL) as u8 + (second & 3) as u8;
                    let z = (cell_z * CELL) as u8 + ((second >> 2) & 3) as u8;
                    let (height, biome, beach) = ground(x, z);
                    if draw >= kind.chance[usize::from(biome)] {
                        continue;
                    }
                    // No tree starts under water, whatever it stands on.
                    if self.field.sea_over(i64::from(height)).is_some() {
                        continue;
                    }
                    let (surface, _) = self.field.top(usize::from(biome), i64::from(height), beach);
                    if surface == BlockId::AIR
                        || !(tree.on.is_empty() || tree.on.contains(&surface))
                    {
                        continue;
                    }
                    found.push(Candidate {
                        strength: mix(second),
                        x: origin_x + i64::from(x),
                        z: origin_z + i64::from(z),
                        ground: height,
                        // Below `heights`, at most 64.
                        height: low + ((second >> 8) % heights) as u8,
                        // At most 256 trees.
                        tree: index as u16,
                    });
                }
            }
            found.shrink_to_fit();
            found
        })
    }

    /// The trees of the chunk column `key`: its candidates that no stronger one
    /// of any kind, of it or of the columns around, is too near to.
    fn trees_of(&self, stage_seed: u64, key: [i64; 2]) -> Arc<Vec<Candidate>> {
        self.stores.trees.get_or_make(key, || {
            let own = self.candidates(stage_seed, key);
            if own.is_empty() {
                return Vec::new();
            }
            // The cell of a candidate in the grid of the 3×3 chunk columns,
            // which starts a chunk before this one.
            let cell = |c: &Candidate| {
                // Within a chunk of the column, so no overflow.
                [c.x - key[0] * 32, c.z - key[1] * 32].map(|v| (v + 32) / CELL)
            };
            let mut grid: Vec<Vec<Candidate>> = vec![Vec::new(); (GRID * GRID) as usize];
            for near in neighbours(key) {
                for c in self.candidates(stage_seed, near).iter() {
                    let [x, z] = cell(c);
                    grid[(z * GRID + x) as usize].push(*c);
                }
            }
            let spacing =
                |c: &Candidate| i64::from(self.trees.as_slice()[usize::from(c.tree)].spacing);
            let beaten = |c: &Candidate| {
                let [x, z] = cell(c);
                self.around.iter().any(|&[dx, dz]| {
                    let (x, z) = (x + dx, z + dz);
                    if !(0..GRID).contains(&x) || !(0..GRID).contains(&z) {
                        return false;
                    }
                    grid[(z * GRID + x) as usize].iter().any(|other| {
                        if other.rank() >= c.rank() {
                            return false;
                        }
                        let near = spacing(c).max(spacing(other));
                        let (dx, dz) = (other.x - c.x, other.z - c.z);
                        dx * dx + dz * dz < near * near
                    })
                })
            };
            let mut trees: Vec<Candidate> = own.iter().filter(|c| !beaten(c)).copied().collect();
            trees.shrink_to_fit();
            trees
        })
    }

    /// The blocks a tree covers, counted up from the surface block under it:
    /// its trunk and its crown.
    fn layers(&self, tree: &Candidate) -> (i64, i64) {
        let trunk = i64::from(tree.height);
        let crown = self.trees.as_slice()[usize::from(tree.tree)].crown;
        crown.map_or((1, trunk), |crown| {
            let (low, high) = crown.layers(trunk);
            (low.min(1), high.max(trunk))
        })
    }
}

/// The chunk column `key` and those around it that the world has.
fn neighbours(key: [i64; 2]) -> impl Iterator<Item = [i64; 2]> {
    let inside = |v: &i64| (ChunkPos::MIN..=ChunkPos::MAX).contains(v);
    let [cx, cz] = key;
    // A chunk's coordinates are within 2^58, so the sums do not overflow.
    (-1..=1).flat_map(move |dz| {
        (-1..=1)
            .map(move |dx| [cx + dx, cz + dz])
            .filter(move |[x, z]| inside(x) && inside(z))
    })
}

/// The chunk being written: its blocks, its lowest block's height and the
/// ground of its columns.
struct Writer<'a> {
    blocks: &'a mut ChunkBlocks,
    bottom: i64,
    column: &'a Column,
}

impl Writer<'_> {
    /// Writes `id` at the local column `(x, z)` and height `y`, if it lies in
    /// the chunk, above the ground of the column, and holds air.
    fn set(&mut self, x: i64, y: i64, z: i64, id: BlockId) {
        let side = i64::from(CHUNK_SIZE);
        let (Ok(x), Ok(z)) = (u8::try_from(x), u8::try_from(z)) else {
            return;
        };
        let local_y = y - self.bottom;
        if i64::from(x) >= side || i64::from(z) >= side || !(0..side).contains(&local_y) {
            return;
        }
        if y <= i64::from(self.column.height(x, z)) {
            return;
        }
        // Below the chunk's side, checked above.
        let local = LocalPos::new(x, local_y as u8, z).expect("below the chunk's side");
        if self.blocks.get(local) == BlockId::AIR {
            self.blocks.set(local, id);
        }
    }
}

impl Stage for TreeStage {
    // The trait ties the name to `self`; other stages may build theirs.
    #[allow(clippy::unnecessary_literal_bound)]
    fn name(&self) -> &str {
        Self::NAME
    }

    fn run(&self, context: &StageContext, blocks: &mut ChunkBlocks) {
        let position = context.position();
        let origin = position.origin();
        let bottom = origin.y;
        // Not `bottom + 32 - 1`, which overflows in the last chunk of the world.
        let top = bottom + i64::from(CHUNK_SIZE - 1);
        // Above every tree there can be, or with nothing above the ground.
        if bottom > self.highest + self.tallest || top <= self.lowest {
            return;
        }
        let key = [position.x(), position.z()];
        let column = self
            .columns
            .get_or_make(key, || self.field.column(origin.x, origin.z));
        if top <= i64::from(column.low()) {
            return;
        }

        let last = i64::from(CHUNK_SIZE - 1);
        // The trees that reach into the chunk, with the local column of each.
        let mut near: Vec<(Candidate, i64, i64)> = Vec::new();
        for around in neighbours(key) {
            for tree in self.trees_of(context.stage_seed(), around).iter() {
                // Within a chunk of this one, so no overflow.
                let (x, z) = (tree.x - origin.x, tree.z - origin.z);
                let kind = &self.trees.as_slice()[usize::from(tree.tree)];
                let radius = i64::from(kind.crown.map_or(0, Crown::radius));
                let (low, high) = self.layers(tree);
                let base = i64::from(tree.ground);
                if x + radius >= 0
                    && x - radius <= last
                    && z + radius >= 0
                    && z - radius <= last
                    && base + high >= bottom
                    && base + low <= top
                {
                    near.push((*tree, x, z));
                }
            }
        }
        // All the trunks before all the crowns, each from the strongest down,
        // and only over air: the first to write a block keeps it.
        near.sort_unstable_by_key(|(tree, ..)| tree.rank());
        let mut writer = Writer {
            blocks,
            bottom,
            column: &column,
        };
        for &(tree, x, z) in &near {
            let trunk = self.trees.as_slice()[usize::from(tree.tree)].trunk;
            let base = i64::from(tree.ground);
            for y in (base + 1).max(bottom)..=(base + i64::from(tree.height)).min(top) {
                writer.set(x, y, z, trunk);
            }
        }
        for &(tree, x, z) in &near {
            let Some(crown) = self.trees.as_slice()[usize::from(tree.tree)].crown else {
                continue;
            };
            let radius = i64::from(crown.radius());
            let (low, high) = crown.layers(i64::from(tree.height));
            let base = i64::from(tree.ground);
            for y in (base + low).max(bottom)..=(base + high).min(top) {
                for dz in (-radius).max(-z)..=radius.min(last - z) {
                    for dx in (-radius).max(-x)..=radius.min(last - x) {
                        if crown.covers(dx, y - base, dz, i64::from(tree.height)) {
                            writer.set(x + dx, y, z + dz, crown.leaves);
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "trees/tests.rs"]
mod tests;
