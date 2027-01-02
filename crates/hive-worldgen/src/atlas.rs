//! What the stages of a generator share: the land they ask about, themselves
//! in running order, the regions of their maps that were made last (ADR 0059),
//! and what they made of the ground of the last chunk columns (ADR 0060).
//!
//! A region is made by the first thread that asks for it and then kept, so a
//! chunk reads what planning a larger piece of the world gave without planning
//! it again; so is the [`Shape`] of a chunk column, that of all the stages that
//! shape the ground together, which the chunks over one another and the trees
//! around read. Making a region reads the land's [`Survey`] alone, and making a
//! shape reads regions and never another shape, so no two threads wait for each
//! other.
//!
//! What is kept follows from the definition and the stages alone, so it
//! changes no block: what was thrown away comes out the same again.
//!
//! An [`Atlas`] holds the stages, so a stage must not hold one: those that lay
//! the land hold the [`Survey`].

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use hive_world::ChunkPos;

use crate::columns::Weigh;
use crate::land::{ChunkGround, Shape, Shaped, Survey};
use crate::stage::{MapContext, ShapeContext, ShapeLand, Stage, StageError};

/// The longest side of a region, in chunks (ADR 0059). The world's sides are a
/// multiple of it, so that regions end where the world does.
pub(crate) const MAX_SIDE: u16 = 256;
/// The most bytes of a region: 1 MiB (ADR 0059).
const MAX_REGION: usize = 1 << 20;
/// The most regions kept, and the most bytes of them, 64 MiB (ADR 0059).
const REGIONS: usize = 4096;
const REGIONS_BYTES: usize = 64 << 20;
/// The most blocks a stage moves the ground by, up or down (ADR 0060).
pub(crate) const MAX_LIMIT: u16 = 256;
/// The most chunk columns whose shape is kept (the plan of M23b), as many as the
/// trees keep: they ask two columns beyond the view. 8 KB each that was touched,
/// so 16 MB at most.
const SHAPES: usize = 2048;

/// A stage in a generator's list.
pub(crate) struct Placed {
    /// Read from the stage once, so that the name checked is the name its seed
    /// comes from and its errors say.
    pub(crate) name: String,
    pub(crate) seed: u64,
    /// The side of its map's regions, in chunks: a power of two up to
    /// [`MAX_SIDE`]. `None` without a map.
    pub(crate) side: Option<u16>,
    /// The most blocks it moves the ground by, up to [`MAX_LIMIT`]. `None` if it
    /// does not shape the ground.
    pub(crate) limit: Option<u16>,
    pub(crate) stage: Box<dyn Stage>,
}

/// What a generator, its contexts and the [`LandView`](crate::LandView)s they
/// give share.
pub(crate) struct Atlas {
    /// `None` with [`Land::Empty`](crate::Land::Empty).
    land: Option<Arc<Survey>>,
    /// In running order.
    stages: Vec<Placed>,
    /// By the index in `stages` of the stage whose map it is, then the region's
    /// x and z, in regions.
    regions: Cells<(usize, [i64; 2]), Arc<[u8]>>,
    /// Whether there is a ground and a stage that shapes it: without one,
    /// `shapes` is never looked into.
    shaping: bool,
    /// By the chunk column's x and z: what all the stages made of it, or `None`
    /// if none touched it.
    shapes: Cells<[i64; 2], Option<Arc<Shape>>>,
}

impl Atlas {
    pub(crate) fn new(land: Option<Arc<Survey>>, stages: Vec<Placed>) -> Self {
        Self {
            shaping: land.is_some() && stages.iter().any(|placed| placed.limit.is_some()),
            land,
            stages,
            regions: Cells::new(REGIONS, REGIONS_BYTES),
            shapes: Cells::new(SHAPES, usize::MAX),
        }
    }

    pub(crate) fn land(&self) -> Option<&Arc<Survey>> {
        self.land.as_ref()
    }

    /// In running order.
    pub(crate) fn stages(&self) -> &[Placed] {
        &self.stages
    }

    /// The region of the map of the stage at index `stage` that is `by` regions
    /// away, x then z, from the one the chunk column `own` is in. Made here if
    /// it is not kept, or waited for if another thread is making it. `None` if
    /// the stage has no map, and outside the world.
    pub(crate) fn region(
        &self,
        stage: usize,
        own: [i64; 2],
        by: [i32; 2],
    ) -> Result<Option<Arc<[u8]>>, StageError> {
        let placed = &self.stages[stage];
        let Some(side) = placed.side.map(i64::from) else {
            return Ok(None);
        };
        // No sum overflows: a chunk's position is far from the ends of an `i64`.
        let position = [
            own[0].div_euclid(side) + i64::from(by[0]),
            own[1].div_euclid(side) + i64::from(by[1]),
        ];
        let world = ChunkPos::MIN.div_euclid(side)..=ChunkPos::MAX.div_euclid(side);
        if !position.iter().all(|p| world.contains(p)) {
            return Ok(None);
        }
        let make = || {
            let context = MapContext::new(position, placed, self.land.as_ref());
            let bytes = placed.stage.map(&context)?;
            if bytes.len() > MAX_REGION {
                let [x, z] = position;
                return Err(context.error(format!(
                    "the region ({x}, {z}) of its map has {} bytes, more than {MAX_REGION}",
                    bytes.len()
                )));
            }
            Ok(bytes.into())
        };
        self.regions.get_or_make((stage, position), make).map(Some)
    }

    /// What the stages make of the ground of the chunk column `chunk`, which the
    /// world must have: `None` if none of them touches it, or if none shapes the
    /// ground at all. Made here if it is not kept, or waited for.
    pub(crate) fn shape(self: &Arc<Self>, chunk: [i64; 2]) -> Shaped {
        match &self.land {
            Some(land) if self.shaping => self.kept_shape(land, chunk),
            _ => Ok(None),
        }
    }

    /// [`shape`](Self::shape) where a stage shapes the ground. Never inlined: in
    /// `Generator::generate`, which every chunk goes through, it made the loads
    /// of a world that shapes nothing some 2 % slower (`load/hills`).
    #[inline(never)]
    fn kept_shape(self: &Arc<Self>, land: &Arc<Survey>, chunk: [i64; 2]) -> Shaped {
        self.shapes
            .get_or_make(chunk, || self.make_shape(land, chunk))
    }

    /// Has each stage that shapes the ground shape that of `chunk`, in running
    /// order, each on what the ones before left.
    fn make_shape(self: &Arc<Self>, land: &Arc<Survey>, chunk: [i64; 2]) -> Shaped {
        let mut shape = None;
        // The land alone, worked out once for all of them.
        let land = ChunkGround::asked(Arc::clone(land), chunk, None);
        for (index, placed) in self.stages.iter().enumerate() {
            let Some(limit) = placed.limit else {
                continue;
            };
            // Before the stage is called, as in `Generator::generate`.
            self.region(index, chunk, [0, 0])?;
            let given = land.shaped_by(shape.clone());
            let asked = ShapeLand::new(Arc::clone(self), chunk, index, given.clone());
            if let Some(made) = placed.stage.shape(&ShapeContext::new(&asked))?
                && let Some(made) = made.over(shape.as_deref(), &given, limit)
            {
                shape = Some(Arc::new(made));
            }
        }
        Ok(shape)
    }

    /// Throws every kept region and shape away.
    pub(crate) fn clear(&self) {
        self.regions.clear();
        self.shapes.clear();
    }

    /// The number of regions kept, and their bytes.
    #[cfg(test)]
    pub(crate) fn kept(&self) -> [usize; 2] {
        let kept = self.regions.lock();
        [kept.slots.len(), kept.entries]
    }

    /// The number of chunk columns whose shape is kept.
    #[cfg(test)]
    pub(crate) fn kept_shapes(&self) -> usize {
        self.shapes.lock().slots.len()
    }
}

impl Weigh for Arc<[u8]> {
    fn entries(&self) -> usize {
        self.len()
    }
}

/// Of a fixed size at most, so only the number of cells bounds them.
impl Weigh for Option<Arc<Shape>> {}

/// Values that cost much to make, by key, each made once: who asks for one that
/// another thread is making waits for it. An error is kept as a value is. First
/// in, first out.
///
/// The [`Store`](crate::columns::Store) of the land's columns lets two threads
/// make the same value instead; a region takes milliseconds of a game's code
/// (ADR 0059), too much to do twice.
struct Cells<K, V> {
    /// The most cells kept.
    max_kept: usize,
    /// The most [`entries`](Weigh::entries) kept, save that the newest cell
    /// stays whatever its size.
    max_entries: usize,
    /// Locked for a look-up only, never while a value is made.
    kept: Mutex<Kept<K, V>>,
}

/// Filled once, by the first thread that asks for it.
type Cell<V> = Arc<OnceLock<Result<V, StageError>>>;

struct Slot<V> {
    cell: Cell<V>,
    /// Those of its value that [`Kept::entries`] counts: 0 until it is filled.
    entries: usize,
}

struct Kept<K, V> {
    slots: BTreeMap<K, Slot<V>>,
    /// The keys of `slots`, the oldest first.
    order: VecDeque<K>,
    /// The sum of the entries of `slots`.
    entries: usize,
}

impl<K: Ord + Copy, V: Weigh + Clone> Cells<K, V> {
    fn new(max_kept: usize, max_entries: usize) -> Self {
        Self {
            max_kept,
            max_entries,
            kept: Mutex::new(Kept {
                slots: BTreeMap::new(),
                order: VecDeque::new(),
                entries: 0,
            }),
        }
    }

    /// The value at `key`, which `make` gives if it is not kept. `make` must
    /// not ask for the same key. If it panics, the next one to ask tries again.
    ///
    /// A cell may leave while it is filled, pushed out by newer ones; who has
    /// it gets its value, and who asks later makes it again.
    fn get_or_make(
        &self,
        key: K,
        make: impl FnOnce() -> Result<V, StageError>,
    ) -> Result<V, StageError> {
        let cell = self.cell(key);
        let mut filled = false;
        let value = cell.get_or_init(|| {
            filled = true;
            make()
        });
        if filled && let Ok(value) = value {
            self.count(key, &cell, value.entries());
        }
        value.clone()
    }

    /// The cell at `key`, kept from now on.
    fn cell(&self, key: K) -> Cell<V> {
        let mut kept = self.lock();
        let kept = &mut *kept;
        match kept.slots.entry(key) {
            Entry::Occupied(slot) => Arc::clone(&slot.get().cell),
            Entry::Vacant(slot) => {
                let cell = Cell::default();
                slot.insert(Slot {
                    cell: Arc::clone(&cell),
                    entries: 0,
                });
                kept.order.push_back(key);
                self.trim(kept);
                cell
            }
        }
    }

    /// Counts the `entries` of the value that `cell` was just filled with.
    fn count(&self, key: K, cell: &Cell<V>, entries: usize) {
        let mut kept = self.lock();
        let kept = &mut *kept;
        // It may have left meanwhile, and another be in its place.
        if let Some(slot) = kept.slots.get_mut(&key)
            && Arc::ptr_eq(&slot.cell, cell)
        {
            slot.entries = entries;
            kept.entries += entries;
            self.trim(kept);
        }
    }

    /// Throws the oldest cells away until both limits hold or one is left.
    fn trim(&self, kept: &mut Kept<K, V>) {
        while kept.order.len() > 1
            && (kept.order.len() > self.max_kept || kept.entries > self.max_entries)
        {
            let Some(oldest) = kept.order.pop_front() else {
                break;
            };
            if let Some(gone) = kept.slots.remove(&oldest) {
                kept.entries -= gone.entries;
            }
        }
    }

    fn clear(&self) {
        let mut kept = self.lock();
        kept.slots.clear();
        kept.order.clear();
        kept.entries = 0;
    }

    fn lock(&self) -> MutexGuard<'_, Kept<K, V>> {
        self.kept
            .lock()
            .expect("nothing panics while the cells are locked")
    }
}

#[cfg(test)]
#[path = "atlas/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "atlas/shape_tests.rs"]
mod shape_tests;
