//! The height and biome of the block columns of a chunk, and the stores a
//! generator keeps what it works out in, by chunk column: the chunks stacked
//! over one another, and their neighbours, share it, so it is worked out once
//! for all of them instead of once for each.
//!
//! What is kept follows from the definition alone, so it changes no block: a
//! value that was thrown away, or was never kept, comes out the same again
//! (ADR 0019).

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};

use hive_world::CHUNK_SIZE;

/// Block columns on a side of a chunk.
const SIDE: usize = CHUNK_SIZE as usize;

/// The most chunk columns kept, first in, first out. The chunks within the
/// largest view distance, 16 chunks, and the two around it, where streaming
/// keeps what it loaded before it unloads it (ADR 0025), stand on 1009 of
/// them; 1024 columns of 5 KB are 5 MB.
pub(crate) const CAPACITY: usize = 1024;

/// The height and biome of each of the 1024 block columns of a chunk, which
/// are those of every chunk above and below it.
pub(crate) struct Column {
    /// By `z`, then `x`.
    heights: [i32; SIDE * SIDE],
    /// The index of each one's biome, in the same order; 0 where there are no
    /// biomes.
    biomes: [u8; SIDE * SIDE],
    /// Whether each one is a beach: bit `x` of word `z`.
    beaches: [u32; SIDE],
    /// The lowest of the heights.
    low: i32,
    /// The highest of the heights.
    high: i32,
}

impl Column {
    /// The column whose height, biome and beach at local `(x, z)` are
    /// `ground(x, z)`, asked for once each, `x` fastest.
    pub(crate) fn new(mut ground: impl FnMut(u8, u8) -> (i32, u8, bool)) -> Self {
        let mut heights = [0; SIDE * SIDE];
        let mut biomes = [0; SIDE * SIDE];
        let mut beaches = [0_u32; SIDE];
        let (mut low, mut high) = (i32::MAX, i32::MIN);
        for (index, (slot, biome)) in heights.iter_mut().zip(&mut biomes).enumerate() {
            // Both below 32.
            let (x, z) = ((index % SIDE) as u8, (index / SIDE) as u8);
            let beach;
            (*slot, *biome, beach) = ground(x, z);
            beaches[usize::from(z)] |= u32::from(beach) << x;
            low = low.min(*slot);
            high = high.max(*slot);
        }
        Self {
            heights,
            biomes,
            beaches,
            low,
            high,
        }
    }

    /// The height at local `(x, z)`, both below 32.
    pub(crate) fn height(&self, x: u8, z: u8) -> i32 {
        self.heights[usize::from(z) * SIDE + usize::from(x)]
    }

    /// The biome's index at local `(x, z)`, both below 32.
    pub(crate) fn biome(&self, x: u8, z: u8) -> u8 {
        self.biomes[usize::from(z) * SIDE + usize::from(x)]
    }

    /// Whether local `(x, z)`, both below 32, is a beach.
    pub(crate) fn beach(&self, x: u8, z: u8) -> bool {
        self.beaches[usize::from(z)] >> x & 1 == 1
    }

    /// The height, biome and beach at local `(x, z)`, both below 32, as
    /// [`new`](Self::new) was given them.
    pub(crate) fn spot(&self, x: u8, z: u8) -> (i32, u8, bool) {
        (self.height(x, z), self.biome(x, z), self.beach(x, z))
    }

    /// Every column's biome.
    pub(crate) fn biomes(&self) -> &[u8] {
        &self.biomes
    }

    /// The lowest height.
    pub(crate) fn low(&self) -> i32 {
        self.low
    }

    /// The highest height.
    pub(crate) fn high(&self) -> i32 {
        self.high
    }
}

/// How many entries a kept value counts for against its store's limit on
/// them, for values that differ much in size.
pub(crate) trait Weigh {
    /// 0 for a value of a fixed size, which only the number of columns bounds.
    fn entries(&self) -> usize {
        0
    }
}

impl Weigh for Column {}

impl<T> Weigh for Vec<T> {
    fn entries(&self) -> usize {
        self.len()
    }
}

/// The columns' heights a generator made last, at most [`CAPACITY`] of them.
pub(crate) type Columns = Store<Column>;

impl Default for Columns {
    fn default() -> Self {
        Self::new(CAPACITY, usize::MAX)
    }
}

/// The values a generator made last, by their chunk columns' `x` and `z`,
/// first in, first out. The threads that generate its chunks share it.
pub(crate) struct Store<V> {
    /// The most values kept.
    max_columns: usize,
    /// The most [`entries`](Weigh::entries) kept, save that the newest value
    /// stays whatever its size.
    max_entries: usize,
    kept: Mutex<Kept<V>>,
}

struct Kept<V> {
    values: BTreeMap<[i64; 2], Arc<V>>,
    /// The keys of `values`, the oldest first.
    order: VecDeque<[i64; 2]>,
    /// The sum of the entries of `values`.
    entries: usize,
}

impl<V: Weigh> Store<V> {
    pub(crate) fn new(max_columns: usize, max_entries: usize) -> Self {
        Self {
            max_columns,
            max_entries,
            kept: Mutex::new(Kept {
                values: BTreeMap::new(),
                order: VecDeque::new(),
                entries: 0,
            }),
        }
    }

    /// The kept value at `key`, if any. It does not renew it.
    pub(crate) fn get(&self, key: [i64; 2]) -> Option<Arc<V>> {
        self.lock().values.get(&key).map(Arc::clone)
    }

    /// The value at `key`: the kept one, or else the one `make` gives, which
    /// is then kept. The lock is not held while `make` runs, so two threads may
    /// both make the value of one key; they make the same one.
    pub(crate) fn get_or_make(&self, key: [i64; 2], make: impl FnOnce() -> V) -> Arc<V> {
        if let Some(value) = self.get(key) {
            return value;
        }
        let value = Arc::new(make());
        let mut kept = self.lock();
        let kept = &mut *kept;
        // Another thread may have kept it meanwhile: the key must be in
        // `order` once.
        if let Entry::Vacant(slot) = kept.values.entry(key) {
            slot.insert(Arc::clone(&value));
            kept.order.push_back(key);
            kept.entries += value.entries();
            while kept.order.len() > 1
                && (kept.order.len() > self.max_columns || kept.entries > self.max_entries)
            {
                let Some(oldest) = kept.order.pop_front() else {
                    break;
                };
                if let Some(gone) = kept.values.remove(&oldest) {
                    kept.entries -= gone.entries();
                }
            }
        }
        value
    }

    /// Throws every kept value away.
    pub(crate) fn clear(&self) {
        let mut kept = self.lock();
        kept.values.clear();
        kept.order.clear();
        kept.entries = 0;
    }

    /// The number of values kept.
    pub(crate) fn len(&self) -> usize {
        self.lock().values.len()
    }

    /// The entries of the values kept.
    #[cfg(test)]
    pub(crate) fn entries(&self) -> usize {
        self.lock().entries
    }

    fn lock(&self) -> MutexGuard<'_, Kept<V>> {
        self.kept
            .lock()
            .expect("nothing panics while the columns are locked")
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    /// A column that tells its key apart from the others.
    fn marked(mark: i32) -> Column {
        Column::new(|x, z| {
            let height = mark + i32::from(x) + 100 * i32::from(z);
            (height, x ^ z, (x + z) % 3 == 0)
        })
    }

    #[test]
    fn a_column_has_each_height_biome_and_their_bounds() {
        let column = marked(-50);
        for z in 0..32 {
            for x in 0..32 {
                assert_eq!(column.height(x, z), -50 + i32::from(x) + 100 * i32::from(z));
                assert_eq!(column.biome(x, z), x ^ z);
                assert_eq!(column.beach(x, z), (x + z) % 3 == 0);
                let spot = (column.height(x, z), column.biome(x, z), column.beach(x, z));
                assert_eq!(column.spot(x, z), spot);
            }
        }
        assert_eq!((column.low(), column.high()), (-50, -50 + 31 + 3100));
    }

    #[test]
    fn the_oldest_column_leaves_when_the_store_is_full() {
        let columns = Columns::default();
        let made = Cell::new(0);
        let get = |key: i64| {
            columns.get_or_make([key, -key], || {
                made.set(made.get() + 1);
                marked(key as i32)
            })
        };
        let capacity = CAPACITY as i64;
        for key in 0..capacity {
            get(key);
            assert_eq!(columns.len(), key as usize + 1);
        }
        // Asking for a kept one makes nothing and does not renew it.
        get(0);
        assert_eq!(made.get(), CAPACITY);
        for key in capacity..capacity + 10 {
            get(key);
            assert_eq!(columns.len(), CAPACITY);
        }
        let before = made.get();
        // The eleventh oldest on are still there.
        get(10);
        get(capacity - 1);
        assert_eq!(made.get(), before);
        // The first one is not, and comes back equal.
        let again = get(0);
        assert_eq!(made.get(), before + 1);
        assert_eq!(again.height(3, 2), 203);
        assert_eq!(columns.len(), CAPACITY);
    }

    #[test]
    fn clearing_throws_every_column_away() {
        let columns = Columns::default();
        for key in 0..3 {
            columns.get_or_make([key, 0], || marked(0));
        }
        columns.clear();
        assert_eq!(columns.len(), 0);
        // And the order starts over: the store fills to its size again.
        for key in 0..CAPACITY as i64 + 5 {
            columns.get_or_make([key, 0], || marked(0));
        }
        assert_eq!(columns.len(), CAPACITY);
    }

    #[test]
    fn a_column_made_twice_at_once_is_kept_once() {
        let columns = Columns::default();
        // The inner call stands for another thread that gets in while `make`
        // runs, with no lock held.
        columns.get_or_make([1, 2], || {
            columns.get_or_make([1, 2], || marked(0));
            marked(0)
        });
        assert_eq!(columns.len(), 1);
        assert_eq!(columns.lock().order.len(), 1);
    }

    #[test]
    fn a_store_keeps_to_both_limits_and_the_newest_stays() {
        let store = Store::<Vec<u8>>::new(3, 10);
        let get = |key: i64, len: usize| store.get_or_make([key, 0], || vec![0; len]);
        for key in 0..5 {
            get(key, 0);
        }
        // The limit on columns.
        assert_eq!((store.len(), store.entries()), (3, 0));
        // The limit on entries throws the oldest out until it holds.
        get(5, 4);
        get(6, 4);
        assert_eq!((store.len(), store.entries()), (3, 8));
        get(7, 6);
        assert_eq!((store.len(), store.entries()), (2, 10));
        assert!(store.get([5, 0]).is_none() && store.get([6, 0]).is_some());
        // A value above the limit by itself stays until the next one.
        get(8, 30);
        assert_eq!((store.len(), store.entries()), (1, 30));
        get(9, 1);
        assert_eq!((store.len(), store.entries()), (1, 1));
        store.clear();
        assert_eq!((store.len(), store.entries()), (0, 0));
    }
}
