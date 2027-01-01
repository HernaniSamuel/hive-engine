//! A chunk's [`CHUNK_SIZE`]³ blocks: [`ChunkBlocks`], which anyone may write,
//! and [`Chunk`], the blocks a world holds with the versions of their last
//! changes, whole and per border.
//!
//! Outside this crate a [`Chunk`] is read-only; only [`World`](crate::World)
//! writes it, so it can stamp the version (ADR 0013).

use std::fmt;

use crate::coords::{CHUNK_SIZE, LocalPos};
use crate::face::Face;
use crate::registry::BlockId;

/// Blocks in a chunk.
const VOLUME: usize = (CHUNK_SIZE as usize).pow(3);

/// Blocks in the border of a chunk on one face.
const BORDER: usize = (CHUNK_SIZE as usize).pow(2);

// The first byte of encoded blocks (ADR 0043) says what follows: one id for
// the whole chunk, every id in storage order, a face's index and the ids of
// that border, or a number of runs and then the length and the id of each.
const TAG_UNIFORM: u8 = 0;
const TAG_FLAT: u8 = 1;
const TAG_BORDER: u8 = 2;
const TAG_RUNS: u8 = 3;

/// The most runs that blocks are encoded as: a run takes 4 bytes, so more than
/// 8 192 would take more than half of the 64 KiB that every id takes, and 8 000
/// stays under it. Terrain has far fewer.
const MAX_RUNS: u16 = 8_000;

/// Where the blocks of the border on `face` lie in storage, in the order they
/// are encoded in.
fn border_indices(face: Face) -> impl Iterator<Item = usize> {
    let side = CHUNK_SIZE as usize;
    // The index is x + 32·z + 1024·y.
    let strides = [1, side * side, side];
    let axis = face.axis();
    let layer = if face.is_positive() { side - 1 } else { 0 };
    let [across, up] = [strides[(axis + 1) % 3], strides[(axis + 2) % 3]];
    let base = layer * strides[axis];
    (0..side).flat_map(move |i| (0..side).map(move |j| base + i * across + j * up))
}

/// Appends the `count` ids of `ids`, each as two little-endian bytes.
fn encode_ids(count: usize, ids: impl Iterator<Item = BlockId>, out: &mut Vec<u8>) {
    let start = out.len();
    out.resize(start + 2 * count, 0);
    for (bytes, id) in out[start..].chunks_exact_mut(2).zip(ids) {
        bytes.copy_from_slice(&id.to_bits().to_le_bytes());
    }
}

/// Appends `ids`, an array of a chunk, as the runs of equal ids in it, in
/// storage order: [`TAG_RUNS`], their number and each one's length and id, all
/// little-endian `u16`. Says `false`, leaving `out` as it was, for more than
/// [`MAX_RUNS`].
fn encode_runs(ids: &[BlockId], out: &mut Vec<u8>) -> bool {
    let start = out.len();
    // The number of runs is written over once they are counted.
    out.extend_from_slice(&[TAG_RUNS, 0, 0]);
    let mut runs = 0;
    for run in ids.chunk_by(|a, b| a == b) {
        if runs == MAX_RUNS {
            out.truncate(start);
            return false;
        }
        runs += 1;
        // A run is at most `VOLUME` long, 32 768.
        out.extend_from_slice(&(run.len() as u16).to_le_bytes());
        out.extend_from_slice(&run[0].to_bits().to_le_bytes());
    }
    out[start + 1..start + 3].copy_from_slice(&runs.to_le_bytes());
    true
}

/// The next `u16` of `bytes`, which moves past it.
fn take_u16(bytes: &mut &[u8]) -> u16 {
    let two = take(bytes, 2);
    u16::from_le_bytes([two[0], two[1]])
}

/// The array that [`encode_runs`] wrote, after its tag; `bytes` moves past it.
fn decode_runs(bytes: &mut &[u8]) -> Box<[BlockId]> {
    let mut ids = Vec::with_capacity(VOLUME);
    for _ in 0..take_u16(bytes) {
        let len = usize::from(take_u16(bytes));
        ids.resize(ids.len() + len, BlockId::from_bits(take_u16(bytes)));
    }
    assert_eq!(ids.len(), VOLUME, "the runs fill a chunk");
    ids.into_boxed_slice()
}

/// The next `len` bytes of `bytes`, which moves past them.
fn take<'a>(bytes: &mut &'a [u8], len: usize) -> &'a [u8] {
    let (head, rest) = bytes.split_at(len);
    *bytes = rest;
    head
}

/// The next `count` ids of `bytes`, which moves past them.
fn decode_ids<'a>(bytes: &mut &'a [u8], count: usize) -> impl Iterator<Item = BlockId> + 'a {
    take(bytes, 2 * count)
        .chunks_exact(2)
        .map(|b| BlockId::from_bits(u16::from_le_bytes([b[0], b[1]])))
}

/// The box around the blocks of a chunk that a write changed: the lowest and
/// highest local coordinate on each axis, both in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ChangedBox {
    min: [u8; 3],
    max: [u8; 3],
}

impl ChangedBox {
    /// The box of the whole chunk.
    const WHOLE: Self = Self {
        min: [0; 3],
        max: [CHUNK_SIZE as u8 - 1; 3],
    };

    /// Grows `changed` to hold the blocks from `from` to `to`.
    fn grow(changed: &mut Option<Self>, from: [u8; 3], to: [u8; 3]) {
        let held = changed.get_or_insert(Self { min: from, max: to });
        for axis in 0..3 {
            held.min[axis] = held.min[axis].min(from[axis]);
            held.max[axis] = held.max[axis].max(to[axis]);
        }
    }

    /// Whether the box reaches the border on `face`.
    fn touches(self, face: Face) -> bool {
        if face.is_positive() {
            self.max[face.axis()] == Self::WHOLE.max[face.axis()]
        } else {
            self.min[face.axis()] == 0
        }
    }
}

/// The rows of a chunk along x that `row` names, as `(y, z, first x)` and where
/// the row lies in storage. `row` gives the first and last x of a row, both in
/// it, and `None` for a row with no block to write.
fn rows(
    row: impl Fn(u8, u8) -> Option<(u8, u8)>,
) -> impl Iterator<Item = (u8, u8, u8, std::ops::RangeInclusive<usize>)> {
    const SIDE: u8 = CHUNK_SIZE as u8;
    let index = |x, y, z| {
        LocalPos::new(x, y, z)
            .expect("a row stays inside its chunk")
            .index()
    };
    (0..SIDE)
        .flat_map(|y| (0..SIDE).map(move |z| (y, z)))
        .filter_map(move |(y, z)| {
            row(y, z).map(|(from, to)| (y, z, from, index(from, y, z)..=index(to, y, z)))
        })
}

/// The blocks of one chunk, a cube of [`CHUNK_SIZE`]³, on their own: no
/// position and no version.
///
/// For code that makes a whole chunk and hands it to a world with
/// [`World::replace_chunk`](crate::World::replace_chunk), such as a generator.
/// It can be written over and reused.
///
/// Any [`BlockId`] can be written here: a world checks the ids against its
/// registry when the blocks are handed to it.
///
/// Storage is private so that it can change to a palette or a tree without
/// touching its users (contract 1). Today it has two forms: one id for a chunk
/// of a single block, with no allocation, or a flat array indexed
/// `x + 32·z + 1024·y` (64 KiB). [`new`](Self::new) and [`fill`](Self::fill)
/// give the first; [`set`](Self::set) of a different id expands it, and only
/// [`compact`](Self::compact) goes back. Equality compares blocks, not forms.
#[derive(Clone)]
pub struct ChunkBlocks {
    storage: Storage,
}

/// How the blocks of a [`ChunkBlocks`] are held.
#[derive(Clone)]
enum Storage {
    /// Every block is this id.
    Uniform(BlockId),
    /// Exactly [`VOLUME`] ids, which may all be equal. A slice rather than an
    /// array so that making one never puts 64 KiB on the stack (small on the
    /// web).
    Flat(Box<[BlockId]>),
}

impl ChunkBlocks {
    /// A chunk of air.
    pub fn new() -> Self {
        Self {
            storage: Storage::Uniform(BlockId::AIR),
        }
    }

    /// The block at `local`.
    pub fn get(&self, local: LocalPos) -> BlockId {
        match &self.storage {
            Storage::Uniform(id) => *id,
            Storage::Flat(ids) => ids[local.index()],
        }
    }

    /// Writes `id` at `local`. It never compacts: see
    /// [`compact`](Self::compact).
    pub fn set(&mut self, local: LocalPos, id: BlockId) {
        match &mut self.storage {
            Storage::Flat(ids) => ids[local.index()] = id,
            Storage::Uniform(all) => {
                let all = *all;
                if all != id {
                    self.expand(all, local, id);
                }
            }
        }
    }

    /// Turns a chunk of `all` into an array, with `id` at `local`. Out of line,
    /// so that [`set`](Self::set) on an array stays small in a generator's loop.
    #[cold]
    #[inline(never)]
    fn expand(&mut self, all: BlockId, local: LocalPos, id: BlockId) {
        let mut ids = vec![all; VOLUME].into_boxed_slice();
        ids[local.index()] = id;
        self.storage = Storage::Flat(ids);
    }

    /// Writes `id` at every position, and frees the array, if there is one.
    pub fn fill(&mut self, id: BlockId) {
        self.storage = Storage::Uniform(id);
    }

    /// Stores the blocks as one id, freeing the array, if they are all equal;
    /// does nothing otherwise. The blocks read the same either way.
    ///
    /// For code that has just written a whole chunk block by block: writes do
    /// not do it themselves.
    pub fn compact(&mut self) {
        if let Storage::Flat(ids) = &self.storage {
            // `VOLUME` is not zero, so there is a first.
            let first = ids[0];
            if ids.iter().all(|&id| id == first) {
                self.storage = Storage::Uniform(first);
            }
        }
    }

    /// Every block, air included: all 32 768 positions in storage order (`x`
    /// fastest, then `z`, then `y`).
    pub fn blocks(&self) -> impl Iterator<Item = (LocalPos, BlockId)> + '_ {
        // One of the two halves is empty, so that both forms are one iterator
        // type, of a length the standard library trusts. The other forms tried
        // were 2 to 2.5 times slower on an array of air in one of the meshers.
        let (ids, one, ones): (&[BlockId], _, _) = match &self.storage {
            Storage::Uniform(id) => (&[], *id, VOLUME),
            Storage::Flat(ids) => (ids, BlockId::AIR, 0),
        };
        ids.iter()
            .copied()
            .chain(std::iter::repeat_n(one, ones))
            .enumerate()
            .map(|(i, id)| (LocalPos::from_index(i), id))
    }

    /// Appends the blocks to `out` as bytes, to send to another copy of the
    /// program (ADR 0043): one id for a chunk stored as one block, which stays
    /// so. An array is sent as its runs of equal ids in storage order, which
    /// takes a fraction of it for terrain, or as all 32 768 ids if it has more
    /// than 8 000 runs; it stays an array either way. The ids are bare numbers
    /// ([`BlockId::to_bits`]), so the bytes are no format: never store them.
    pub fn encode(&self, out: &mut Vec<u8>) {
        match &self.storage {
            Storage::Uniform(id) => {
                out.push(TAG_UNIFORM);
                encode_ids(1, std::iter::once(*id), out);
            }
            Storage::Flat(ids) => {
                if !encode_runs(ids, out) {
                    out.push(TAG_FLAT);
                    encode_ids(VOLUME, ids.iter().copied(), out);
                }
            }
        }
    }

    /// The blocks that [`encode`](Self::encode) wrote at the start of `bytes`,
    /// in the form they had; `bytes` moves past them. Those of a
    /// [`Chunk::encode_border`] are air outside that border.
    ///
    /// # Panics
    ///
    /// May panic on bytes that neither wrote.
    pub fn decode(bytes: &mut &[u8]) -> Self {
        let storage = match take(bytes, 1)[0] {
            TAG_UNIFORM => {
                Storage::Uniform(decode_ids(bytes, 1).next().expect("one id was asked for"))
            }
            TAG_FLAT => Storage::Flat(decode_ids(bytes, VOLUME).collect()),
            TAG_RUNS => Storage::Flat(decode_runs(bytes)),
            TAG_BORDER => {
                let face = Face::ALL[usize::from(take(bytes, 1)[0])];
                let mut ids = vec![BlockId::AIR; VOLUME].into_boxed_slice();
                for (index, id) in border_indices(face).zip(decode_ids(bytes, BORDER)) {
                    ids[index] = id;
                }
                Storage::Flat(ids)
            }
            tag => panic!("no encoding of blocks starts with {tag}"),
        };
        Self { storage }
    }

    /// The blocks of a stage of a game's (ADR 0056): `bytes` is every id as two
    /// little-endian bytes, in the order of [`blocks`](Self::blocks), as
    /// [`write_ids`](Self::write_ids) gives them. They stay an array, also if
    /// all are equal.
    ///
    /// Unlike [`decode`](Self::decode), the ids may be any number a game made
    /// up.
    ///
    /// # Errors
    ///
    /// The first id that a registry of `known` blocks did not give.
    ///
    /// # Panics
    ///
    /// If there are not 65 536 bytes.
    pub fn from_ids(mut bytes: &[u8], known: usize) -> Result<Self, BlockId> {
        assert_eq!(bytes.len(), 2 * VOLUME, "an id for each block of a chunk");
        let storage = Storage::Flat(decode_ids(&mut bytes, VOLUME).collect());
        let blocks = Self { storage };
        match blocks.first_id_from(known) {
            Some(id) => Err(id),
            None => Ok(blocks),
        }
    }

    /// Writes every id into `out`, in place of what it held: what
    /// [`from_ids`](Self::from_ids) reads, 65 536 bytes.
    pub fn write_ids(&self, out: &mut Vec<u8>) {
        out.clear();
        match &self.storage {
            Storage::Uniform(id) => encode_ids(VOLUME, std::iter::repeat(*id), out),
            Storage::Flat(ids) => encode_ids(VOLUME, ids.iter().copied(), out),
        }
    }

    /// Whether [`write_rows`](Self::write_rows), given the same, would change
    /// a block. It reads only, so that a chunk someone else holds is not copied
    /// for nothing.
    pub(crate) fn rows_would_change(
        &self,
        id: BlockId,
        row: impl Fn(u8, u8) -> Option<(u8, u8)>,
        writes: impl Fn(BlockId) -> bool,
    ) -> bool {
        let changes = |old: BlockId| old != id && writes(old);
        match &self.storage {
            Storage::Uniform(old) => changes(*old) && rows(row).next().is_some(),
            Storage::Flat(ids) => {
                rows(row).any(|(.., range)| ids[range].iter().any(|&old| changes(old)))
            }
        }
    }

    /// Writes `id` over the blocks that `writes` accepts in the rows that `row`
    /// names (see [`rows`]), and gives the box around those that changed, or
    /// `None` if none did. `whole` says that `row` names every block, and `any`
    /// that `writes` accepts every id: the two together need no array.
    ///
    /// A chunk that changed ends compact if its blocks are all equal; one that
    /// did not keeps its form.
    pub(crate) fn write_rows(
        &mut self,
        id: BlockId,
        whole: bool,
        any: bool,
        row: impl Fn(u8, u8) -> Option<(u8, u8)>,
        writes: impl Fn(BlockId) -> bool,
    ) -> Option<ChangedBox> {
        let changes = |old: BlockId| old != id && writes(old);
        if let Storage::Uniform(old) = self.storage {
            // One lookup for the whole chunk.
            if !changes(old) || rows(&row).next().is_none() {
                return None;
            }
            if whole {
                self.storage = Storage::Uniform(id);
                return Some(ChangedBox::WHOLE);
            }
            self.storage = Storage::Flat(vec![old; VOLUME].into_boxed_slice());
        }
        let Storage::Flat(ids) = &mut self.storage else {
            unreachable!("a chunk of one block was expanded or returned above");
        };
        // With both, what is there only says what changed.
        let replaced = whole && any;
        let mut bounds = None;
        for (y, z, from, range) in rows(row) {
            let row = &mut ids[range];
            let Some(first) = row.iter().position(|&old| changes(old)) else {
                continue;
            };
            let last = row
                .iter()
                .rposition(|&old| changes(old))
                .expect("there is a first");
            // Both are below 32, the longest a row is.
            ChangedBox::grow(
                &mut bounds,
                [from + first as u8, y, z],
                [from + last as u8, y, z],
            );
            if !replaced {
                for old in &mut row[first..=last] {
                    if writes(*old) {
                        *old = id;
                    }
                }
            }
        }
        if bounds.is_some() {
            if replaced {
                self.storage = Storage::Uniform(id);
            } else {
                self.compact();
            }
        }
        bounds
    }

    /// The id of every block, if the blocks are stored as one: `None` for an
    /// array, even of equal ids.
    pub fn uniform(&self) -> Option<BlockId> {
        match self.storage {
            Storage::Uniform(id) => Some(id),
            Storage::Flat(_) => None,
        }
    }

    /// Whether every block is air.
    pub(crate) fn is_air(&self) -> bool {
        match &self.storage {
            Storage::Uniform(id) => *id == BlockId::AIR,
            Storage::Flat(ids) => ids.iter().all(|&id| id == BlockId::AIR),
        }
    }

    /// The first id, in storage order, whose index is not below `len`: one
    /// that a registry of `len` blocks did not give.
    pub(crate) fn first_id_from(&self, len: usize) -> Option<BlockId> {
        let unknown = |id: &BlockId| id.index() >= len;
        match &self.storage {
            Storage::Uniform(id) => Some(*id).filter(unknown),
            Storage::Flat(ids) => ids.iter().copied().find(unknown),
        }
    }

    /// Makes these blocks equal to `other`'s and takes its form, keeping the
    /// allocation when both are arrays.
    pub(crate) fn copy_from(&mut self, other: &Self) {
        match (&mut self.storage, &other.storage) {
            (Storage::Flat(ids), Storage::Flat(new)) => ids.copy_from_slice(new),
            (storage, new) => *storage = new.clone(),
        }
    }

    fn non_air(&self) -> usize {
        match &self.storage {
            Storage::Uniform(BlockId::AIR) => 0,
            Storage::Uniform(_) => VOLUME,
            Storage::Flat(ids) => ids.iter().filter(|&&id| id != BlockId::AIR).count(),
        }
    }
}

impl PartialEq for ChunkBlocks {
    fn eq(&self, other: &Self) -> bool {
        match (&self.storage, &other.storage) {
            (Storage::Uniform(a), Storage::Uniform(b)) => a == b,
            (Storage::Flat(a), Storage::Flat(b)) => a == b,
            (Storage::Uniform(one), Storage::Flat(ids))
            | (Storage::Flat(ids), Storage::Uniform(one)) => ids.iter().all(|id| id == one),
        }
    }
}

impl Eq for ChunkBlocks {}

impl Default for ChunkBlocks {
    /// A chunk of air, as [`ChunkBlocks::new`].
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for ChunkBlocks {
    // Not the blocks: there are 32 768.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChunkBlocks")
            .field("non_air_blocks", &self.non_air())
            .field("compact", &self.uniform().is_some())
            .finish_non_exhaustive()
    }
}

/// A chunk of a world: [`CHUNK_SIZE`]³ blocks, the version of their last
/// change and one of the last change to each border.
///
/// It is only read outside the crate: [`get`], [`blocks`], [`version`] and
/// [`border_version`]. The
/// storage is private (contract 1), as [`ChunkBlocks`]'s is.
///
/// A clone copies the blocks (64 KiB, or one id for a chunk stored compactly)
/// and keeps the versions: it is the same content.
/// [`World::share_chunk`](crate::World::share_chunk) shares one without
/// copying.
///
/// [`get`]: Chunk::get
/// [`blocks`]: Chunk::blocks
/// [`version`]: Chunk::version
/// [`border_version`]: Chunk::border_version
#[derive(Clone)]
pub struct Chunk {
    blocks: ChunkBlocks,
    version: u64,
    /// The version of the last change to each border, indexed by
    /// [`Face::index`].
    borders: [u64; 6],
}

impl Chunk {
    /// A chunk of air, at version 0: the world stamps it when it first changes
    /// a block.
    pub(crate) fn new() -> Self {
        Self {
            blocks: ChunkBlocks::new(),
            version: 0,
            borders: [0; 6],
        }
    }

    /// A chunk holding a copy of `blocks`, without filling it with air first.
    pub(crate) fn with_blocks(blocks: &ChunkBlocks, version: u64) -> Self {
        Self {
            blocks: blocks.clone(),
            version,
            borders: [version; 6],
        }
    }

    /// The block at `local`.
    pub fn get(&self, local: LocalPos) -> BlockId {
        self.blocks.get(local)
    }

    /// Every block of the chunk, air included: all 32 768 positions in storage
    /// order (`x` fastest, then `z`, then `y`).
    pub fn blocks(&self) -> impl Iterator<Item = (LocalPos, BlockId)> + '_ {
        self.blocks.blocks()
    }

    /// The id of every block, if the chunk is stored compactly, as one: `Some`
    /// for a chunk written whole from compact blocks
    /// ([`ChunkBlocks::compact`]), unless they equal the blocks it held: that
    /// is no change, and an array stays one. A write of a different block ends
    /// that, and writing it back does not restore it, so `None` does not mean
    /// that the blocks differ.
    pub fn uniform(&self) -> Option<BlockId> {
        self.blocks.uniform()
    }

    /// The bytes the chunk's blocks take on the heap: 0 for a chunk stored as
    /// one id ([`uniform`](Self::uniform)), 65 536 for an array. The `Chunk`
    /// itself is not counted.
    pub fn heap_bytes(&self) -> usize {
        match self.uniform() {
            Some(_) => 0,
            None => VOLUME * size_of::<BlockId>(),
        }
    }

    /// The version of the last change to this chunk, taken from the world's
    /// counter (ADR 0013): it grows with every change, and no two changes of
    /// one world share a value, so a reader that kept the version it saw knows
    /// whether the chunk changed since. Never 0 for a chunk a world holds.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// The version of the last change to the border on `face`: the layer of
    /// 32 × 32 blocks touching that face of the chunk, which is all of this
    /// chunk that the mesh of the neighbour across `face` reads (ADR 0023).
    ///
    /// It is 0 while that layer has only ever been air, as for a missing
    /// neighbour, and rightly: the neighbour's mesh is the same either way. A
    /// chunk replaced or restored whole takes its new version on all six,
    /// changed or not.
    pub fn border_version(&self, face: Face) -> u64 {
        self.borders[face.index() as usize]
    }

    /// Appends the chunk's blocks to `out` as
    /// [`ChunkBlocks::encode`] does, to send to another copy of the program
    /// (ADR 0043). The versions are not sent.
    pub fn encode(&self, out: &mut Vec<u8>) {
        self.blocks.encode(out);
    }

    /// Appends the border on `face` to `out`: the 32 × 32 blocks touching that
    /// face, or one id for a chunk stored as one block. It is all of a chunk
    /// that the mesh of its neighbour there reads
    /// ([`border_version`](Self::border_version)). The chunk decoded from it
    /// is air outside the border, except one stored as one block, which stays
    /// so.
    pub fn encode_border(&self, face: Face, out: &mut Vec<u8>) {
        match &self.blocks.storage {
            Storage::Uniform(_) => self.blocks.encode(out),
            Storage::Flat(ids) => {
                out.push(TAG_BORDER);
                out.push(face.index() as u8);
                encode_ids(BORDER, border_indices(face).map(|index| ids[index]), out);
            }
        }
    }

    /// The chunk that [`encode`](Self::encode) or
    /// [`encode_border`](Self::encode_border) wrote at the start of `bytes`;
    /// `bytes` moves past it.
    ///
    /// It belongs to no world, and is for code that reads blocks, such as a
    /// mesher: its versions are all 0, whatever it holds.
    ///
    /// # Panics
    ///
    /// May panic on bytes that neither wrote.
    pub fn decode(bytes: &mut &[u8]) -> Self {
        Self {
            blocks: ChunkBlocks::decode(bytes),
            version: 0,
            borders: [0; 6],
        }
    }

    /// Writes `id` at `local` and says whether the block changed. The versions
    /// are the caller's to stamp.
    pub(crate) fn set(&mut self, local: LocalPos, id: BlockId) -> bool {
        let changed = self.blocks.get(local) != id;
        self.blocks.set(local, id);
        changed
    }

    /// All the blocks, without the versions: to compare with others, or to
    /// keep apart from the world.
    pub fn content(&self) -> &ChunkBlocks {
        &self.blocks
    }

    /// The blocks, to write. The versions are the caller's to stamp.
    pub(crate) fn content_mut(&mut self) -> &mut ChunkBlocks {
        &mut self.blocks
    }

    /// Copies `blocks` over the chunk's. The versions are the caller's to
    /// stamp.
    pub(crate) fn replace(&mut self, blocks: &ChunkBlocks) {
        self.blocks.copy_from(blocks);
    }

    /// Stamps the chunk's version, and no border's.
    pub(crate) fn set_version(&mut self, version: u64) {
        self.version = version;
    }

    /// Stamps the borders that hold the block at `local`: none for a block
    /// inside, up to three for a corner.
    pub(crate) fn stamp_borders(&mut self, local: LocalPos, version: u64) {
        let at = [local.x(), local.y(), local.z()];
        for face in Face::ALL {
            let layer = if face.is_positive() {
                CHUNK_SIZE - 1
            } else {
                0
            };
            if i32::from(at[face.axis()]) == layer {
                self.borders[face.index() as usize] = version;
            }
        }
    }

    /// Stamps the chunk, and the borders that the box around the changed
    /// blocks reaches.
    pub(crate) fn stamp_changed(&mut self, changed: ChangedBox, version: u64) {
        self.version = version;
        for face in Face::ALL {
            if changed.touches(face) {
                self.borders[face.index() as usize] = version;
            }
        }
    }

    /// Stamps the chunk and all six borders, for a chunk written whole.
    pub(crate) fn stamp_whole(&mut self, version: u64) {
        self.version = version;
        self.borders = [version; 6];
    }
}

impl fmt::Debug for Chunk {
    // Not the blocks: there are 32 768.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Chunk")
            .field("version", &self.version)
            .field("non_air_blocks", &self.blocks.non_air())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u16) -> BlockId {
        // Ids are made by registries only; the tests of this module need not
        // care which.
        let mut builder = crate::RegistryBuilder::new();
        let mut last = BlockId::AIR;
        for i in 0..n {
            last = builder
                .register(
                    &format!("game:b{i}"),
                    crate::BlockProperties {
                        color: [1.0; 3],
                        opaque: true,
                        textures: None,
                    },
                )
                .unwrap();
        }
        last
    }

    #[test]
    fn a_new_chunk_is_air_at_version_zero() {
        let chunk = Chunk::new();
        assert_eq!(chunk.version(), 0);
        assert!(Face::ALL.iter().all(|&f| chunk.border_version(f) == 0));
        assert!(chunk.blocks().all(|(_, b)| b == BlockId::AIR));
    }

    #[test]
    fn blocks_visits_every_position_in_index_order() {
        let mut chunk = Chunk::new();
        let stone = id(1);
        chunk.set(LocalPos::new(3, 2, 1).unwrap(), stone);
        let all: Vec<_> = chunk.blocks().collect();
        assert_eq!(all.len(), 32_768);
        for (i, (pos, _)) in all.iter().enumerate() {
            assert_eq!(pos.index(), i);
        }
        // x is the fastest axis, then z, then y.
        assert_eq!(all[1].0, LocalPos::new(1, 0, 0).unwrap());
        assert_eq!(all[32].0, LocalPos::new(0, 0, 1).unwrap());
        assert_eq!(all[1024].0, LocalPos::new(0, 1, 0).unwrap());
        assert_eq!(all[32_767].0, LocalPos::new(31, 31, 31).unwrap());
        let solid: Vec<_> = all.iter().filter(|(_, b)| *b != BlockId::AIR).collect();
        assert_eq!(solid.len(), 1);
        assert_eq!(solid[0].0, LocalPos::new(3, 2, 1).unwrap());
    }

    #[test]
    fn set_says_whether_the_block_changed() {
        let mut chunk = Chunk::new();
        let stone = id(1);
        let at = LocalPos::new(0, 0, 0).unwrap();
        assert!(!chunk.set(at, BlockId::AIR));
        assert!(chunk.set(at, stone));
        assert!(!chunk.set(at, stone));
        assert_eq!(chunk.get(at), stone);
    }

    #[test]
    fn chunk_blocks_are_air_until_written_and_read_back() {
        let mut blocks = ChunkBlocks::default();
        assert!(blocks == ChunkBlocks::new());
        assert!(blocks.is_air());
        assert_eq!(blocks.blocks().count(), 32_768);

        let stone = id(1);
        let at = LocalPos::new(3, 2, 1).unwrap();
        blocks.set(at, stone);
        assert_eq!(blocks.get(at), stone);
        assert!(!blocks.is_air());
        let solid: Vec<_> = blocks
            .blocks()
            .filter(|&(_, b)| b != BlockId::AIR)
            .collect();
        assert_eq!(solid, [(at, stone)]);

        blocks.fill(stone);
        assert!(blocks.blocks().all(|(_, b)| b == stone));
        assert!(format!("{blocks:?}").contains("non_air_blocks: 32768"));
        blocks.fill(BlockId::AIR);
        assert!(blocks.is_air());
    }

    fn at(x: u8, y: u8, z: u8) -> LocalPos {
        LocalPos::new(x, y, z).unwrap()
    }

    /// `id` everywhere, in the array form.
    fn flat(id: BlockId) -> ChunkBlocks {
        let mut blocks = ChunkBlocks::new();
        blocks.fill(id);
        let other = if id == BlockId::AIR {
            self::id(1)
        } else {
            BlockId::AIR
        };
        blocks.set(at(0, 0, 0), other);
        blocks.set(at(0, 0, 0), id);
        assert_eq!(blocks.uniform(), None);
        blocks
    }

    #[test]
    fn the_two_forms_of_the_same_blocks_are_equal() {
        let stone = id(1);
        for one in [BlockId::AIR, stone] {
            let mut compact = ChunkBlocks::new();
            compact.fill(one);
            let flat = flat(one);
            assert_eq!(compact.uniform(), Some(one));
            assert_eq!(compact, flat);
            assert_eq!(flat, compact);
            assert!(flat == flat.clone() && compact == compact.clone());
            assert!(compact.blocks().eq(flat.blocks()));
            assert_eq!(compact.is_air(), flat.is_air());
            assert_eq!(compact.non_air(), flat.non_air());
            assert_eq!(compact.first_id_from(1), flat.first_id_from(1));
        }

        // Differing in the last block only, in either order.
        let mut mixed = flat(stone);
        mixed.set(at(31, 31, 31), BlockId::AIR);
        let mut compact = ChunkBlocks::new();
        compact.fill(stone);
        assert_ne!(compact, mixed);
        assert_ne!(mixed, compact);
        assert!(compact != ChunkBlocks::new());
    }

    #[test]
    fn set_expands_and_keeps_the_other_blocks() {
        let (stone, dirt) = (id(1), id(2));
        let mut blocks = ChunkBlocks::new();
        blocks.fill(stone);
        blocks.set(at(3, 2, 1), stone);
        assert_eq!(blocks.uniform(), Some(stone), "nothing changed");

        blocks.set(at(3, 2, 1), dirt);
        assert_eq!(blocks.uniform(), None);
        assert_eq!(blocks.blocks().count(), VOLUME);
        for (local, found) in blocks.blocks() {
            let wanted = if local == at(3, 2, 1) { dirt } else { stone };
            assert_eq!(found, wanted, "{local:?}");
            assert_eq!(blocks.get(local), wanted, "{local:?}");
        }
    }

    #[test]
    fn a_uniform_chunk_takes_no_heap_and_one_with_a_block_changed_an_array() {
        let mut compact = ChunkBlocks::new();
        compact.fill(id(1));
        let mut chunk = Chunk::with_blocks(&compact, 1);
        assert_eq!(Chunk::new().heap_bytes(), 0);
        assert_eq!(chunk.heap_bytes(), 0);

        assert!(chunk.set(at(3, 2, 1), id(2)));
        assert_eq!(chunk.heap_bytes(), 65_536);
        // Writing it back leaves the array.
        assert!(chunk.set(at(3, 2, 1), id(1)));
        assert_eq!(chunk.heap_bytes(), 65_536);
    }

    #[test]
    fn only_compact_goes_back_to_one_id() {
        let stone = id(1);
        let mut blocks = flat(stone);
        blocks.compact();
        assert_eq!(blocks.uniform(), Some(stone));
        blocks.compact();
        assert_eq!(blocks.uniform(), Some(stone));

        // Mixed blocks stay as they are, wherever the odd one is.
        for odd in [at(0, 0, 0), at(31, 31, 31)] {
            let mut mixed = flat(stone);
            mixed.set(odd, BlockId::AIR);
            let before = mixed.clone();
            mixed.compact();
            assert_eq!(mixed.uniform(), None);
            assert!(mixed == before);
        }
    }

    #[test]
    fn copying_over_takes_the_sources_form() {
        let (stone, dirt) = (id(1), id(2));
        let mut compact = ChunkBlocks::new();
        compact.fill(dirt);
        for source in [compact, flat(dirt)] {
            for mut target in [ChunkBlocks::new(), flat(stone)] {
                target.copy_from(&source);
                assert_eq!(target.uniform(), source.uniform());
                assert!(target == source);
            }
        }
    }

    /// What `encode` wrote, decoded, after bytes that must be left alone.
    fn decoded(encode: impl FnOnce(&mut Vec<u8>)) -> Chunk {
        let mut bytes = vec![0xAA];
        encode(&mut bytes);
        bytes.push(0xBB);
        let mut rest = &bytes[1..];
        let chunk = Chunk::decode(&mut rest);
        assert_eq!(rest, [0xBB], "decoding reads its own bytes and no more");
        chunk
    }

    /// Blocks that differ from place to place, so that a wrong order shows.
    fn patterned() -> Chunk {
        let ids = [BlockId::AIR, id(1), id(2), id(3), id(4)];
        let mut chunk = Chunk::new();
        for i in 0..VOLUME {
            chunk.set(
                LocalPos::from_index(i),
                ids[(i + i / 32 * 3 + i / 1024) % 5],
            );
        }
        chunk
    }

    #[test]
    fn a_chunk_survives_its_bytes_in_both_forms() {
        let mixed = patterned();
        let back = decoded(|out| mixed.encode(out));
        assert!(back.content() == mixed.content());
        assert_eq!(back.uniform(), None);

        // One block stays one block, and an array of equal ids an array.
        for blocks in [ChunkBlocks::new(), flat(id(1))] {
            let chunk = Chunk::with_blocks(&blocks, 3);
            let back = decoded(|out| chunk.encode(out));
            assert_eq!(back.uniform(), chunk.uniform());
            assert!(back.content() == &blocks);
            assert_eq!(back.version(), 0);
        }
        let mut compact = ChunkBlocks::new();
        compact.fill(id(2));
        let chunk = Chunk::with_blocks(&compact, 3);
        for face in Face::ALL {
            let back = decoded(|out| chunk.encode_border(face, out));
            assert_eq!(back.uniform(), Some(id(2)), "{face:?}");
        }
        assert_eq!(decoded(|out| chunk.encode(out)).uniform(), Some(id(2)));
    }

    #[test]
    fn ids_go_out_and_come_back_as_numbers() {
        let stone = id(2);
        let mut blocks = ChunkBlocks::new();
        blocks.fill(stone);
        let mut bytes = vec![9; 3];
        blocks.write_ids(&mut bytes);
        assert_eq!(bytes, [2, 0].repeat(32_768));
        // An array, though all are equal.
        let back = ChunkBlocks::from_ids(&bytes, 3).expect("known");
        assert!(back == blocks && back.uniform().is_none());

        // In storage order: x, then z, then y.
        blocks.set(LocalPos::new(1, 2, 3).unwrap(), BlockId::from_bits(0x0102));
        blocks.write_ids(&mut bytes);
        let at = 2 * (1 + 32 * 3 + 1024 * 2);
        assert_eq!(bytes[at..at + 2], [2, 1]);
        assert!(ChunkBlocks::from_ids(&bytes, 0x0103) == Ok(blocks));
        assert_eq!(
            ChunkBlocks::from_ids(&bytes, 0x0102),
            Err(BlockId::from_bits(0x0102))
        );
        assert_eq!(ChunkBlocks::from_ids(&bytes, 1), Err(stone));
    }

    #[test]
    #[should_panic(expected = "an id for each block of a chunk")]
    fn ids_for_part_of_a_chunk_are_refused() {
        let _ = ChunkBlocks::from_ids(&vec![0; 65_534], 1);
    }

    #[test]
    fn a_border_survives_its_bytes_and_brings_no_other_layer() {
        let chunk = patterned();
        for face in Face::ALL {
            let back = decoded(|out| chunk.encode_border(face, out));
            let layer = if face.is_positive() { 31 } else { 0 };
            for (local, found) in back.blocks() {
                let at = [local.x(), local.y(), local.z()];
                let wanted = if at[face.axis()] == layer {
                    chunk.get(local)
                } else {
                    BlockId::AIR
                };
                assert_eq!(found, wanted, "{face:?} at {local:?}");
            }
            // Only the layer travels, with the tag and the face.
            let mut bytes = Vec::new();
            chunk.encode_border(face, &mut bytes);
            assert_eq!(bytes.len(), 2 + 2 * BORDER, "{face:?}");
        }
    }

    /// The bytes of `blocks`, checked to come back as they were, in their form.
    fn sent(blocks: &ChunkBlocks) -> Vec<u8> {
        let chunk = Chunk::with_blocks(blocks, 1);
        let back = decoded(|out| chunk.encode(out));
        assert!(back.content() == blocks);
        assert_eq!(back.uniform(), blocks.uniform());
        let mut bytes = Vec::new();
        blocks.encode(&mut bytes);
        bytes
    }

    /// An array of `runs` runs: single blocks of two ids in turn, and then one
    /// run of a third up to the end.
    fn of_runs(runs: usize) -> ChunkBlocks {
        let ids = [id(1), id(2), id(3)];
        let mut blocks = flat(ids[2]);
        for i in 0..runs - 1 {
            blocks.set(LocalPos::from_index(i), ids[i % 2]);
        }
        blocks
    }

    #[test]
    fn terrain_takes_under_a_quarter_of_the_array() {
        // Hills of stone under dirt under grass, as the generator makes: the
        // surface crosses the chunk, so most layers are broken into many runs.
        let [stone, dirt, grass] = [id(1), id(2), id(3)];
        let mut blocks = ChunkBlocks::new();
        for i in 0..VOLUME {
            let local = LocalPos::from_index(i);
            let [x, y, z] = [local.x(), local.y(), local.z()].map(f32::from);
            let height = (16.0 + 6.0 * (x / 7.0).sin() + 5.0 * (z / 9.0).cos()).floor();
            let block = match height - y {
                depth if depth <= 0.0 => BlockId::AIR,
                depth if depth <= 1.0 => grass,
                depth if depth <= 4.0 => dirt,
                _ => stone,
            };
            blocks.set(local, block);
        }
        let bytes = sent(&blocks);
        assert_eq!(bytes[0], TAG_RUNS);
        assert!(bytes.len() < 65_536 / 4, "{} bytes", bytes.len());

        // A block changed in the middle of a run splits it in three.
        let runs = u16::from_le_bytes([bytes[1], bytes[2]]);
        blocks.set(at(16, 0, 16), dirt);
        let changed = sent(&blocks);
        assert_eq!(u16::from_le_bytes([changed[1], changed[2]]), runs + 2);
        assert_eq!(changed.len(), bytes.len() + 2 * 4);
    }

    #[test]
    fn an_array_of_equal_ids_is_one_run_and_stays_an_array() {
        for one in [BlockId::AIR, id(1)] {
            let bytes = sent(&flat(one));
            assert_eq!(bytes.len(), 1 + 2 + 4);
            assert_eq!(bytes[..5], [TAG_RUNS, 1, 0, 0, 0x80]);
        }
    }

    #[test]
    fn blocks_of_more_than_8_000_runs_are_sent_whole() {
        let bytes = sent(&of_runs(8_000));
        assert_eq!(bytes[0], TAG_RUNS);
        assert_eq!(bytes.len(), 1 + 2 + 4 * 8_000);

        let bytes = sent(&of_runs(8_001));
        assert_eq!(bytes[0], TAG_FLAT);
        assert_eq!(bytes.len(), 1 + 2 * VOLUME);

        // A checkerboard: no two blocks in storage order are equal along x.
        let [one, two] = [id(1), id(2)];
        let mut board = ChunkBlocks::new();
        for i in 0..VOLUME {
            let local = LocalPos::from_index(i);
            let even = (local.x() + local.y() + local.z()).is_multiple_of(2);
            board.set(local, if even { one } else { two });
        }
        let bytes = sent(&board);
        assert_eq!(bytes[0], TAG_FLAT);
        assert_eq!(bytes.len(), 1 + 2 * VOLUME);
    }

    #[test]
    fn debug_of_a_full_chunk_is_short() {
        let mut chunk = Chunk::new();
        let stone = id(1);
        for i in 0..32_768 {
            chunk.set(LocalPos::from_index(i), stone);
        }
        chunk.set_version(7);
        let text = format!("{chunk:?}");
        assert!(text.contains("version: 7"), "{text}");
        assert!(text.contains("non_air_blocks: 32768"), "{text}");
        assert!(text.len() < 100, "{text}");
    }
}
