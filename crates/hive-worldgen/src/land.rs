//! The ground of the land the engine places, which any stage may ask for
//! through its [`StageContext`](crate::StageContext) (ADR 0055), and the
//! heights and biomes a generator keeps of it.
//!
//! [`Survey`] is the one place that knows which land it is: it turns the noise
//! of the hills or of the biomes into [`Ground`], and lays over it the
//! [`Shape`] that stages gave the ground (ADR 0060), which it is handed. The
//! stages that lay the land share its kept columns; every other stage, the trees
//! included, sees only what this module says.

use std::cell::Cell;
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

use hive_world::{BlockId, CHUNK_SIZE, ChunkPos, WorldPos};

use crate::biomes::{BiomeField, ground_bounds, kept};
use crate::columns::{Column, ColumnSpot, Columns};
use crate::sea::Sea;
use crate::stage::StageError;
use crate::terrain::Hills;

/// Block columns on a side of a chunk.
const SIDE: usize = CHUNK_SIZE as usize;

/// The ground of one block column: what the engine's land is there, without
/// the blocks other stages write on it. [`StageContext::ground`] answers it as
/// the stages shaped it ([`Stage::shape`]), and [`Generator::ground`] as the
/// land alone has it.
///
/// [`StageContext::ground`]: crate::StageContext::ground
/// [`Stage::shape`]: crate::Stage::shape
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
/// [`StageContext::chunk_ground`](crate::StageContext::chunk_ground) gives, and
/// [`ShapeContext::given`](crate::ShapeContext::given).
///
/// What the generator did not keep is worked out when it is asked for, each
/// block column once, so that a few of them cost little. A clone shares what was
/// worked out.
#[derive(Clone)]
pub struct ChunkGround {
    land: Arc<Survey>,
    spots: Spots,
}

/// Where a [`ChunkGround`] reads from.
#[derive(Clone)]
enum Spots {
    /// A column the generator keeps, or kept when this was made.
    Kept(Arc<Column>),
    /// The noise.
    Asked {
        /// The first block of the chunk column, x then z.
        origin: [i64; 2],
        /// What was asked for of the land alone, by z, then x. Behind a
        /// pointer, being 12 KB; shared by the grounds that the stages that
        /// shape one chunk column are given, which differ in `shape`.
        found: Rc<[Cell<Option<ColumnSpot>>; SIDE * SIDE]>,
        /// What lies over the land.
        shape: Option<Arc<Shape>>,
    },
}

impl ChunkGround {
    /// That of the chunk column `chunk` (x, then z), worked out as it is asked
    /// for.
    pub(crate) fn asked(land: Arc<Survey>, chunk: [i64; 2], shape: Option<Arc<Shape>>) -> Self {
        Self {
            land,
            spots: Spots::Asked {
                origin: chunk.map(|c| c * i64::from(CHUNK_SIZE)),
                found: Rc::new([const { Cell::new(None) }; SIDE * SIDE]),
                shape,
            },
        }
    }

    /// The same land with `over` over it, for one that is
    /// [worked out](Self::asked): both share what either asks for.
    pub(crate) fn shaped_by(&self, over: Option<Arc<Shape>>) -> Self {
        let mut ground = self.clone();
        if let Spots::Asked { shape, .. } = &mut ground.spots {
            *shape = over;
        }
        ground
    }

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
        self.spot(x, z).height.into()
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

    fn spot(&self, x: u8, z: u8) -> ColumnSpot {
        // An `x` too large would read another column.
        assert!(
            usize::from(x) < SIDE && usize::from(z) < SIDE,
            "({x}, {z}) is not in a chunk"
        );
        match &self.spots {
            Spots::Kept(column) => column.spot(x, z),
            Spots::Asked {
                origin,
                found,
                shape,
            } => {
                let cell = &found[usize::from(z) * SIDE + usize::from(x)];
                let spot = cell.get().unwrap_or_else(|| {
                    let spot = self
                        .land
                        .spot(origin[0] + i64::from(x), origin[1] + i64::from(z));
                    cell.set(Some(spot));
                    spot
                });
                self.land.shaped(spot, shape.as_deref(), x, z)
            }
        }
    }
}

/// What a stage makes of the ground of a chunk column
/// ([`Stage::shape`](crate::Stage::shape)): of each of its 32×32 block columns,
/// that it is left as it was given, or its height and top block.
#[derive(Clone, PartialEq, Eq)]
pub struct Shape {
    /// By z, then x; `None` for a column left. Behind a pointer, being 8 KB.
    columns: Box<[Option<SetColumn>; SIDE * SIDE]>,
}

/// The height of a block column that a stage set, and the top block it named or
/// `None` for the land's own.
type SetColumn = (i32, Option<BlockId>);

impl Default for Shape {
    fn default() -> Self {
        Self {
            columns: Box::new([None; SIDE * SIDE]),
        }
    }
}

impl fmt::Debug for Shape {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let set = self.columns.iter().flatten().count();
        f.debug_struct("Shape")
            .field("set", &set)
            .finish_non_exhaustive()
    }
}

impl Shape {
    /// One that leaves every block column as it was given.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the block column at local `(x, z)`: the height of its top block, and
    /// that block, or `None` for the one the land has at that height, whatever
    /// an earlier stage named. The last one set counts. What lies under it is
    /// the land's.
    ///
    /// The engine brings the height to within the stage's limit
    /// ([`Stage::shapes`](crate::Stage::shapes)) of the one given.
    ///
    /// # Panics
    ///
    /// Panics if `x` or `z` is not below 32.
    pub fn set(&mut self, x: u8, z: u8, height: i64, surface: Option<BlockId>) {
        // No ground is near the ends of an `i32`, so the limit takes over.
        let height = height.clamp(i32::MIN.into(), i32::MAX.into()) as i32;
        self.columns[Self::index(x, z)] = Some((height, surface));
    }

    /// The block column at local `(x, z)`, or `None` if it was left.
    fn at(&self, x: u8, z: u8) -> Option<SetColumn> {
        self.columns[Self::index(x, z)]
    }

    fn index(x: u8, z: u8) -> usize {
        // An `x` too large would be another column.
        assert!(
            usize::from(x) < SIDE && usize::from(z) < SIDE,
            "({x}, {z}) is not in a chunk"
        );
        usize::from(z) * SIDE + usize::from(x)
    }

    /// What a stage that was given `ground`, shaped by `earlier`, made of it with
    /// this: the heights within `limit` of those given, and `earlier` where it
    /// set nothing. `None` if it set nothing at all.
    pub(crate) fn over(
        mut self,
        earlier: Option<&Self>,
        ground: &ChunkGround,
        limit: u16,
    ) -> Option<Self> {
        if self.columns.iter().all(Option::is_none) {
            return None;
        }
        for (index, column) in self.columns.iter_mut().enumerate() {
            // Both below 32.
            let (x, z) = ((index % SIDE) as u8, (index / SIDE) as u8);
            if let Some((height, _)) = column {
                // Within 65 536 + 4096 of zero and 256 more a stage.
                let given = ground.spot(x, z).height;
                *height = (*height).clamp(given - i32::from(limit), given + i32::from(limit));
            } else {
                *column = earlier.and_then(|earlier| earlier.at(x, z));
            }
        }
        Some(self)
    }
}

/// What the stages that shape the ground made of a chunk column, all together:
/// `None` if none touched it.
pub(crate) type Shaped = Result<Option<Arc<Shape>>, StageError>;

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
    /// The most blocks the stages together move a height by, up or down.
    moved: i64,
    /// Those of the chunks made last, [`CAPACITY`](crate::columns::CAPACITY)
    /// at most, as the stages shaped them.
    columns: Columns,
}

impl Survey {
    fn new(field: Field, moved: i64) -> Arc<Self> {
        Arc::new(Self {
            field,
            moved,
            columns: Columns::default(),
        })
    }

    /// That of `hills`, whose heights the stages move by `moved` blocks at most.
    pub(crate) fn of_hills(hills: Arc<Hills>, moved: i64) -> Arc<Self> {
        Self::new(Field::Hills(hills), moved)
    }

    /// As [`of_hills`](Self::of_hills), of biomes.
    pub(crate) fn of_biomes(field: Arc<BiomeField>, moved: i64) -> Arc<Self> {
        Self::new(Field::Biomes(field), moved)
    }

    /// The store of the kept columns.
    pub(crate) fn columns(&self) -> &Columns {
        &self.columns
    }

    /// The column of the chunks at `chunk` (x, then z), which is kept from now
    /// on. `shape` says what the stages made of its ground, and is not asked if
    /// the column is kept.
    ///
    /// # Errors
    ///
    /// That of `shape`.
    pub(crate) fn column(
        &self,
        chunk: [i64; 2],
        shape: impl FnOnce() -> Shaped,
    ) -> Result<Arc<Column>, StageError> {
        self.columns.get_or_make(chunk, || {
            let shape = shape()?;
            // `chunk` is that of a `ChunkPos`, so its blocks are in range.
            let first = chunk.map(|c| c * i64::from(CHUNK_SIZE));
            let at = |x, z| (first[0] + i64::from(x), first[1] + i64::from(z));
            let shaped = |spot, x, z| self.shaped(spot, shape.as_deref(), x, z);
            // Matched here and not by `spot` for each of them, which took 10 %
            // longer in the hills (the benchmark `generate/surface`).
            Ok(match &self.field {
                Field::Hills(hills) => Column::new(|local_x, local_z| {
                    let (x, z) = at(local_x, local_z);
                    shaped(hills.kept(x, z), local_x, local_z)
                }),
                Field::Biomes(field) => Column::new(|local_x, local_z| {
                    let (x, z) = at(local_x, local_z);
                    shaped(kept(field.at(x, z)), local_x, local_z)
                }),
            })
        })
    }

    /// The ground of the block column `(x, z)` in the land alone, worked out for
    /// it alone: the kept columns are neither read nor filled.
    pub(crate) fn at(&self, x: i64, z: i64) -> Ground {
        self.ground(self.spot(x, z))
    }

    /// The ground of the block column `(x, z)` for a stage at work on the
    /// chunk `own`, as [`chunk_ground`](Self::chunk_ground) has it.
    ///
    /// # Errors
    ///
    /// That of `shape`.
    pub(crate) fn ground_from(
        &self,
        own: ChunkPos,
        x: i64,
        z: i64,
        shape: impl Fn([i64; 2]) -> Shaped,
    ) -> Result<Ground, StageError> {
        let block = WorldPos::new(x, 0, z);
        let (chunk, local) = (block.chunk(), block.local());
        let chunk = [chunk.x(), chunk.z()];
        let spot = if let Some(column) = self.stored(own, chunk, &shape)? {
            column.spot(local.x(), local.z())
        } else {
            let shape = shape(chunk)?;
            self.shaped(self.spot(x, z), shape.as_deref(), local.x(), local.z())
        };
        Ok(self.ground(spot))
    }

    /// The ground of the chunk column `chunk` (x, then z) for a stage at work
    /// on the chunk `own`; `None` outside the world. Only the column of `own`
    /// is made and kept: another one is read if it is kept, and otherwise
    /// worked out here and thrown away, so that it pushes out none that the
    /// view needs. `shape` says what the stages made of the ground of a chunk
    /// column, and is not asked for one that is kept.
    ///
    /// # Errors
    ///
    /// That of `shape`.
    pub(crate) fn chunk_ground(
        self: &Arc<Self>,
        own: ChunkPos,
        chunk: [i64; 2],
        shape: impl Fn([i64; 2]) -> Shaped,
    ) -> Result<Option<ChunkGround>, StageError> {
        if !chunk
            .iter()
            .all(|c| (ChunkPos::MIN..=ChunkPos::MAX).contains(c))
        {
            return Ok(None);
        }
        let land = Arc::clone(self);
        Ok(Some(match self.stored(own, chunk, &shape)? {
            Some(column) => ChunkGround {
                land,
                spots: Spots::Kept(column),
            },
            None => ChunkGround::asked(land, chunk, shape(chunk)?),
        }))
    }

    /// The kept column `chunk`, which is made first if it is that of `own`.
    fn stored(
        &self,
        own: ChunkPos,
        chunk: [i64; 2],
        shape: impl Fn([i64; 2]) -> Shaped,
    ) -> Result<Option<Arc<Column>>, StageError> {
        if chunk == [own.x(), own.z()] {
            self.column(chunk, || shape(chunk)).map(Some)
        } else {
            Ok(self.columns.get(chunk))
        }
    }

    /// Those of the ground as the stages may shape it.
    pub(crate) fn bounds(&self) -> Bounds {
        let ((lowest, highest), sea) = match &self.field {
            Field::Hills(hills) => (hills.bounds(), None),
            Field::Biomes(field) => (ground_bounds(field.biomes(), field.sea()), field.sea()),
        };
        Bounds {
            lowest: lowest - self.moved,
            highest: highest + self.moved,
            sea_level: sea.map(Sea::level_block),
        }
    }

    /// `spot` of the land, at local `(x, z)` of a chunk column, with `shape`
    /// over it: the one place that says what a shape does to the ground.
    fn shaped(&self, spot: ColumnSpot, shape: Option<&Shape>, x: u8, z: u8) -> ColumnSpot {
        let Some((height, top)) = shape.and_then(|shape| shape.at(x, z)) else {
            return spot;
        };
        // One moved off the heights of a beach is no beach; none becomes one.
        let beach = match &self.field {
            Field::Hills(_) => false,
            Field::Biomes(field) => spot.beach && field.beach_at(height.into()),
        };
        ColumnSpot {
            height,
            beach,
            top,
            ..spot
        }
    }

    /// The block column `(x, z)` as the noise gives it.
    fn spot(&self, x: i64, z: i64) -> ColumnSpot {
        match &self.field {
            Field::Hills(hills) => hills.kept(x, z),
            Field::Biomes(field) => kept(field.at(x, z)),
        }
    }

    /// What a stage is told of a block column.
    fn ground(&self, spot: ColumnSpot) -> Ground {
        let height = i64::from(spot.height);
        match &self.field {
            Field::Hills(hills) => Ground {
                height,
                biome: None,
                water: None,
                surface: hills.top(spot),
            },
            Field::Biomes(field) => Ground {
                height,
                biome: Some(usize::from(spot.biome)),
                water: field
                    .sea_over(height)
                    .filter(|sea| sea.water != BlockId::AIR)
                    .map(Sea::level_block),
                surface: field.top(spot).0,
            },
        }
    }
}

#[cfg(test)]
#[path = "land/tests.rs"]
pub(crate) mod tests;
