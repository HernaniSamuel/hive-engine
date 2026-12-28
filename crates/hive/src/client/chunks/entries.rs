//! [`Entries`]: the cache's entries with the bytes of their geometry kept as a
//! sum. A module of its own, so that nothing else reaches the map or the sum
//! to change one without the other.

use std::collections::BTreeMap;
use std::ops::Deref;

use hive_world::ChunkPos;

use super::Entry;

/// The entries of the cache, with the sum of their geometry's bytes. It reads
/// as the map it holds, and only its own methods change it, so that the sum
/// cannot fall behind: its fields are private to this module.
#[derive(Debug, Default)]
pub(super) struct Entries {
    map: BTreeMap<ChunkPos, Entry>,
    /// The sum of `Geometry::heap_bytes` over `map`.
    heap_bytes: usize,
}

impl Entries {
    /// The bytes the geometry's vectors have allocated, over all entries.
    pub(super) fn heap_bytes(&self) -> usize {
        self.heap_bytes
    }

    pub(super) fn insert(&mut self, pos: ChunkPos, entry: Entry) {
        self.heap_bytes += entry.geometry.heap_bytes();
        if let Some(old) = self.map.insert(pos, entry) {
            self.heap_bytes -= old.geometry.heap_bytes();
        }
    }

    /// Changes the entry at `pos`, which `new` makes first if there is none.
    pub(super) fn change(
        &mut self,
        pos: ChunkPos,
        new: impl FnOnce() -> Entry,
        change: impl FnOnce(&mut Entry),
    ) {
        let before = self
            .map
            .get(&pos)
            .map_or(0, |entry| entry.geometry.heap_bytes());
        let entry = self.map.entry(pos).or_insert_with(new);
        change(entry);
        self.heap_bytes = self.heap_bytes - before + entry.geometry.heap_bytes();
    }

    pub(super) fn remove(&mut self, pos: ChunkPos) {
        if let Some(old) = self.map.remove(&pos) {
            self.heap_bytes -= old.geometry.heap_bytes();
        }
    }

    /// Drops the entries of the chunks `keep` says no to.
    pub(super) fn retain(&mut self, mut keep: impl FnMut(ChunkPos) -> bool) {
        let heap_bytes = &mut self.heap_bytes;
        self.map.retain(|&pos, entry| {
            let kept = keep(pos);
            if !kept {
                *heap_bytes -= entry.geometry.heap_bytes();
            }
            kept
        });
    }
}

#[cfg(test)]
impl Entries {
    /// What [`heap_bytes`](Self::heap_bytes) should be, added up entry by
    /// entry.
    pub(super) fn added_up(&self) -> usize {
        self.map
            .values()
            .map(|entry| entry.geometry.heap_bytes())
            .sum()
    }
}

impl Deref for Entries {
    type Target = BTreeMap<ChunkPos, Entry>;

    fn deref(&self) -> &Self::Target {
        &self.map
    }
}
