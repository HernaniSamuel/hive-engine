//! The ground of the land the engine places, which any stage may ask for
//! through its [`StageContext`](crate::StageContext) (ADR 0055), and the
//! heights and biomes a generator keeps of it.
//!
//! [`Survey`] is the one place that knows which land it is: it turns the noise
//! of the hills or of the biomes into [`Ground`]. The stages that lay the land
//! share its kept columns; every other stage, the trees included, sees only
//! what this module says.

use std::cell::Cell;
use std::sync::Arc;

use hive_world::{BlockId, CHUNK_SIZE, ChunkPos, WorldPos};

use crate::biomes::{BiomeField, ground_bounds, kept};
use crate::columns::{Column, Columns};
use crate::sea::Sea;
use crate::terrain::Hills;

/// Block columns on a side of a chunk.
const SIDE: usize = CHUNK_SIZE as usize;

/// The ground of one block column: what the engine's land is there, without
/// what other stages write on it. [`StageContext::ground`] and
/// [`Generator::ground`] answer it.
///
/// [`StageContext::ground`]: crate::StageContext::ground
/// [`Generator::ground`]: crate::Generator::ground
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ground {
    /// The height of the surface block.
    pub height: i64,
    /// The index of the column's biome in [`Biomes::as_slice`]; `None` in the
    /// hills.
    ///
    /// [`Biomes::as_slice`]: crate::Biomes::as_slice
    pub biome: Option<usize>,
    /// The height of the top block of the water over the column, where the
    /// sea's level is above the surface; `None` elsewhere, and where the sea's
    /// water is air.
    pub water: Option<i64>,
    /// The block at `height`: the top of the ground, which is the sea's bed
    /// where there is water.
    pub surface: BlockId,
}

/// The ground of the 32×32 block columns of a chunk column, which
/// [`StageContext::chunk_ground`](crate::StageContext::chunk_ground) gives.
///
/// What the generator did not keep is worked out when it is asked for, each
/// block column once, so that a few of them cost little.
pub struct ChunkGround {
    land: Arc<Survey>,
    spots: Spots,
}

/// The height, the biome's index and whether it is a beach of one block
/// column, as a [`Column`] keeps them.
type Spot = (i32, u8, bool);

/// Where a [`ChunkGround`] reads from.
enum Spots {
    /// A column the generator keeps, or kept when this was made.
    Kept(Arc<Column>),
    /// The noise.
    Asked {
        /// The first block of the chunk column, x then z.
        origin: [i64; 2],
        /// What was asked for, by z, then x. In a box, being 8 KB.
        found: Box<[Cell<Option<Spot>>; SIDE * SIDE]>,
    },
}

impl ChunkGround {
    /// The ground of the block column at local `(x, z)`.
    ///
    /// # Panics
    ///
    /// Panics if `x` or `z` is not below 32.
    pub fn at(&self, x: u8, z: u8) -> Ground {
        self.land.ground(self.spot(x, z))
    }

    /// The height at local `(x, z)`, for those who need nothing else of it.
    ///
    /// # Panics
    ///
    /// As [`at`](Self::at).
    pub(crate) fn height(&self, x: u8, z: u8) -> i64 {
        self.spot(x, z).0.into()
    }

    /// The lowest height. Works out every column that is not kept.
    pub(crate) fn lowest(&self) -> i64 {
        match &self.spots {
            Spots::Kept(column) => column.low().into(),
            Spots::Asked { .. } => {
                let side = CHUNK_SIZE as u8;
                (0..side)
                    .flat_map(|z| (0..side).map(move |x| (x, z)))
                    .map(|(x, z)| self.height(x, z))
                    .min()
                    .expect("a chunk has columns")
            }
        }
    }

    fn spot(&self, x: u8, z: u8) -> Spot {
        // An `x` too large would read another column.
        assert!(
            usize::from(x) < SIDE && usize::from(z) < SIDE,
            "({x}, {z}) is not in a chunk"
        );
        match &self.spots {
            Spots::Kept(column) => column.spot(x, z),
            Spots::Asked { origin, found } => {
                let cell = &found[usize::from(z) * SIDE + usize::from(x)];
                cell.get().unwrap_or_else(|| {
                    let spot = self
                        .land
                        .spot(origin[0] + i64::from(x), origin[1] + i64::from(z));
                    cell.set(Some(spot));
                    spot
                })
            }
        }
    }
}

/// The heights no ground of a land is beyond.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Bounds {
    /// No ground is lower.
    pub(crate) lowest: i64,
    /// No ground or water is higher.
    pub(crate) highest: i64,
    /// The level of the sea, if there is one: ground below it is the sea's
    /// bed, also where the sea's water is air and [`Ground::water`] is `None`.
    pub(crate) sea_level: Option<i64>,
}

/// Which land it is, with its noise built once.
enum Field {
    Hills(Arc<Hills>),
    Biomes(Arc<BiomeField>),
}

/// What says the ground of a land, and the columns kept of it. A generator and
/// its stages share one.
pub(crate) struct Survey {
    field: Field,
    /// Those of the chunks made last, [`CAPACITY`](crate::columns::CAPACITY)
    /// at most.
    columns: Columns,
}

impl Survey {
    fn new(field: Field) -> Arc<Self> {
        Arc::new(Self {
            field,
            columns: Columns::default(),
        })
    }

    pub(crate) fn of_hills(hills: Arc<Hills>) -> Arc<Self> {
        Self::new(Field::Hills(hills))
    }

    pub(crate) fn of_biomes(field: Arc<BiomeField>) -> Arc<Self> {
        Self::new(Field::Biomes(field))
    }

    /// The store of the kept columns.
    pub(crate) fn columns(&self) -> &Columns {
        &self.columns
    }

    /// The column of the chunks at `chunk` (x, then z), which is kept from now
    /// on.
    pub(crate) fn column(&self, chunk: [i64; 2]) -> Arc<Column> {
        self.columns.get_or_make(chunk, || {
            // `chunk` is that of a `ChunkPos`, so its blocks are in range.
            let [x, z] = chunk.map(|c| c * i64::from(CHUNK_SIZE));
            match &self.field {
                Field::Hills(hills) => hills.column(x, z),
                Field::Biomes(field) => field.column(x, z),
            }
        })
    }

    /// The ground of the block column `(x, z)`, worked out for it alone: the
    /// kept columns are neither read nor filled.
    pub(crate) fn at(&self, x: i64, z: i64) -> Ground {
        self.ground(self.spot(x, z))
    }

    /// The ground of the block column `(x, z)` for a stage at work on the
    /// chunk `own`, as [`chunk_ground`](Self::chunk_ground) has it.
    pub(crate) fn ground_from(&self, own: ChunkPos, x: i64, z: i64) -> Ground {
        let block = WorldPos::new(x, 0, z);
        let (chunk, local) = (block.chunk(), block.local());
        match self.stored(own, [chunk.x(), chunk.z()]) {
            Some(column) => self.ground(column.spot(local.x(), local.z())),
            None => self.at(x, z),
        }
    }

    /// The ground of the chunk column `chunk` (x, then z) for a stage at work
    /// on the chunk `own`; `None` outside the world. Only the column of `own`
    /// is made and kept: another one is read if it is kept, and otherwise
    /// worked out here and thrown away, so that it pushes out none that the
    /// view needs.
    pub(crate) fn chunk_ground(
        self: &Arc<Self>,
        own: ChunkPos,
        chunk: [i64; 2],
    ) -> Option<ChunkGround> {
        if !chunk
            .iter()
            .all(|c| (ChunkPos::MIN..=ChunkPos::MAX).contains(c))
        {
            return None;
        }
        let spots = match self.stored(own, chunk) {
            Some(column) => Spots::Kept(column),
            None => Spots::Asked {
                origin: chunk.map(|c| c * i64::from(CHUNK_SIZE)),
                found: Box::new([const { Cell::new(None) }; SIDE * SIDE]),
            },
        };
        Some(ChunkGround {
            land: Arc::clone(self),
            spots,
        })
    }

    /// The kept column `chunk`, which is made first if it is that of `own`.
    fn stored(&self, own: ChunkPos, chunk: [i64; 2]) -> Option<Arc<Column>> {
        if chunk == [own.x(), own.z()] {
            Some(self.column(chunk))
        } else {
            self.columns.get(chunk)
        }
    }

    pub(crate) fn bounds(&self) -> Bounds {
        match &self.field {
            Field::Hills(hills) => {
                let (lowest, highest) = hills.bounds();
                Bounds {
                    lowest,
                    highest,
                    sea_level: None,
                }
            }
            Field::Biomes(field) => {
                let (lowest, highest) = ground_bounds(field.biomes(), field.sea());
                Bounds {
                    lowest,
                    highest,
                    sea_level: field.sea().map(Sea::level_block),
                }
            }
        }
    }

    /// The block column `(x, z)` as the noise gives it.
    fn spot(&self, x: i64, z: i64) -> Spot {
        match &self.field {
            Field::Hills(hills) => hills.kept(x, z),
            Field::Biomes(field) => kept(field.at(x, z)),
        }
    }

    /// What a stage is told of a block column.
    fn ground(&self, (height, biome, beach): Spot) -> Ground {
        let height = i64::from(height);
        match &self.field {
            Field::Hills(hills) => Ground {
                height,
                biome: None,
                water: None,
                surface: hills.surface(),
            },
            Field::Biomes(field) => {
                let biome = usize::from(biome);
                Ground {
                    height,
                    biome: Some(biome),
                    water: field
                        .sea_over(height)
                        .filter(|sea| sea.water != BlockId::AIR)
                        .map(Sea::level_block),
                    surface: field.top(biome, height, beach).0,
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "land/tests.rs"]
pub(crate) mod tests;
