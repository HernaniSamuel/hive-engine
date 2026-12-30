//! The height and biome of the block columns of a chunk, and the ones a
//! generator keeps:
//! the chunks stacked over one another share them, so the noise of a column is
//! worked out once for all of them instead of once for each.
//!
//! What is kept is only what the noise gave, so it changes no block: a column
//! that was thrown away, or was never kept, comes out the same again
//! (ADR 0019).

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
    /// The lowest of the heights.
    low: i32,
    /// The highest of the heights.
    high: i32,
}

impl Column {
    /// The column whose height and biome at local `(x, z)` are
    /// `ground(x, z)`, asked for once each, `x` fastest.
    pub(crate) fn new(mut ground: impl FnMut(u8, u8) -> (i32, u8)) -> Self {
        let mut heights = [0; SIDE * SIDE];
        let mut biomes = [0; SIDE * SIDE];
        let (mut low, mut high) = (i32::MAX, i32::MIN);
        for (index, (slot, biome)) in heights.iter_mut().zip(&mut biomes).enumerate() {
            // Both below 32.
            let (x, z) = ((index % SIDE) as u8, (index / SIDE) as u8);
            (*slot, *biome) = ground(x, z);
            low = low.min(*slot);
            high = high.max(*slot);
        }
        Self {
            heights,
            biomes,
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

/// The columns a generator made last, at most [`CAPACITY`] of them, by their
/// chunks' `x` and `z`. The threads that generate its chunks share it.
#[derive(Default)]
pub(crate) struct Columns(Mutex<Kept>);

#[derive(Default)]
struct Kept {
    columns: BTreeMap<[i64; 2], Arc<Column>>,
    /// The keys of `columns`, the oldest first.
    order: VecDeque<[i64; 2]>,
}

impl Columns {
    /// The column at `key`: the kept one, or else the one `make` gives, which
    /// is then kept. The lock is not held while `make` runs, so two threads may
    /// both make the column of one key; they make the same one.
    pub(crate) fn get_or_make(&self, key: [i64; 2], make: impl FnOnce() -> Column) -> Arc<Column> {
        if let Some(column) = self.lock().columns.get(&key) {
            return Arc::clone(column);
        }
        let column = Arc::new(make());
        let mut kept = self.lock();
        // Another thread may have kept it meanwhile: the key must be in
        // `order` once.
        if kept.columns.insert(key, Arc::clone(&column)).is_none() {
            kept.order.push_back(key);
            if kept.order.len() > CAPACITY
                && let Some(oldest) = kept.order.pop_front()
            {
                kept.columns.remove(&oldest);
            }
        }
        column
    }

    /// Throws every kept column away.
    pub(crate) fn clear(&self) {
        let mut kept = self.lock();
        kept.columns.clear();
        kept.order.clear();
    }

    /// The number of columns kept.
    pub(crate) fn len(&self) -> usize {
        self.lock().columns.len()
    }

    fn lock(&self) -> MutexGuard<'_, Kept> {
        self.0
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
        Column::new(|x, z| (mark + i32::from(x) + 100 * i32::from(z), x ^ z))
    }

    #[test]
    fn a_column_has_each_height_biome_and_their_bounds() {
        let column = marked(-50);
        for z in 0..32 {
            for x in 0..32 {
                assert_eq!(column.height(x, z), -50 + i32::from(x) + 100 * i32::from(z));
                assert_eq!(column.biome(x, z), x ^ z);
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
}
