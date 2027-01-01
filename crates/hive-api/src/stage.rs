//! Stages of generation that a game writes: what it declares and asks for, the
//! code that runs, and the chunk and the ground that code sees (ADR 0055, 0056,
//! 0057).
//!
//! A game declares each with [`Setup::stage`](crate::Setup::stage), lists the
//! ones it wants in [`WorldGenDef::stages`](crate::WorldGenDef::stages) and
//! gives the code as a [`Stages`] by [`Game::stages`](crate::Game::stages). The
//! engine copies that for each thread that makes chunks and hands it one
//! [`StageChunk`] at a time, a thin type over [`StageHost`], as
//! [`World`](crate::World) is over [`Host`](crate::Host).
//!
//! A chunk crosses as its 65 536 bytes: the ids as little-endian `u16`, x
//! fastest, then z, then y. [`StageChunk`] holds it so, and asks for it only if
//! the stage looks at a block of a chunk that is not all one.

use std::fmt;

use crate::{BlockId, CHUNK_SIZE, ChunkPos, LocalPos};

/// Block columns on a side of a chunk.
const SIDE: usize = CHUNK_SIZE as usize;

/// The bytes of a chunk's blocks: an id of two for each of the 32³.
pub(crate) const CHUNK_BYTES: usize = 2 * SIDE * SIDE * SIDE;

/// Block columns in a chunk column.
pub(crate) const COLUMNS: usize = SIDE * SIDE;

/// A stage a game declared, as a number assigned at run time.
///
/// Ids follow the order of declaration, from 0. One can be made from any
/// number, so the engine checks each one it is given.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StageId(u8);

impl StageId {
    /// The handle of the stage at position `index` of the declarations.
    pub const fn new(index: u8) -> Self {
        Self(index)
    }

    /// The id as an index, below 32 for a declared one.
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

/// A biome, as its position in [`StageWorld::biomes`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BiomeId(u16);

impl BiomeId {
    /// The handle of the biome at position `index` of the names.
    pub const fn new(index: u16) -> Self {
        Self(index)
    }

    /// The id as an index, below 256 for a biome of the world.
    pub const fn index(self) -> usize {
        self.0 as usize
    }
}

/// A stage as declared with [`Setup::stage`](crate::Setup::stage) (ADR 0057).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StageDef {
    /// The name, `namespace:name`; the `hive` namespace is the engine's. The
    /// stage's seeds come from it, and a save names the terrain by it.
    pub name: String,
    /// Raise it when what the stage writes changes: the world is then another
    /// terrain, with edits of its own. While it stays, edited chunks are kept
    /// as they are and only the others follow the new code.
    pub version: u32,
    /// The names of the values [`StageUse::values`] gives, in its order: each 1
    /// to 64 of `a-z`, `0-9` and `_`, none twice, at most 16.
    pub values: Vec<String>,
}

/// Where among the engine's stages one of the game's runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Place {
    /// After the land is laid and before the trees grow on it. They grow where
    /// the land says and write only over air, so what the stage wrote stays.
    BeforeTrees,
    /// After the trees.
    AfterTrees,
}

/// A stage a world is made with: an entry of
/// [`WorldGenDef::stages`](crate::WorldGenDef::stages).
#[derive(Clone, Debug, PartialEq)]
pub struct StageUse {
    /// Which stage.
    pub stage: StageId,
    /// Where it runs. Those of one place run in the order listed.
    pub place: Place,
    /// Its values, one for each name of [`StageDef::values`], all finite.
    pub values: Vec<f32>,
}

/// The code of a game's stages, which [`Game::stages`](crate::Game::stages)
/// gives (ADR 0056).
///
/// The engine runs copies of it, one for each thread that makes chunks, apart
/// from the tick. It may hold what `init` learned, such as block ids, but never
/// the state of the game: what a stage writes depends on the definition and the
/// place alone. Chunks come in any order, each to any copy, and the same one
/// may be asked for again, so a copy may only keep what it would work out
/// again. To agree on every platform it must use no math that differs between
/// them, such as `f32::sin` (ADR 0019), and not iterate over a hash map.
pub trait Stages: Send + 'static {
    /// Another one that does the same, for another thread.
    fn copy(&self) -> Box<dyn Stages>;

    /// Tells this copy the world it makes chunks of: before its first chunk,
    /// and again whenever that is another, or the same after another. What it
    /// kept of the last one no longer holds, since anything of the definition
    /// may have changed, the ground included.
    fn start(&mut self, world: &StageWorld);

    /// Writes what `stage` adds to `chunk`. Each stage listed for the world is
    /// run once on each chunk, in the order listed.
    fn run(&mut self, stage: StageId, chunk: &mut StageChunk<'_>);
}

/// The world a copy of [`Stages`] makes chunks of.
#[derive(Clone, Debug, PartialEq)]
pub struct StageWorld {
    /// The world's seed.
    pub seed: u64,
    /// The names of the biomes, sorted, which a [`BiomeId`] indexes: empty for
    /// a land without biomes.
    pub biomes: Vec<String>,
    /// The stages listed for it, in the order they run.
    pub stages: Vec<StageStart>,
}

/// A stage of a [`StageWorld`].
#[derive(Clone, Debug, PartialEq)]
pub struct StageStart {
    /// Which stage.
    pub stage: StageId,
    /// Its seed in this world, from the world's seed and the stage's name: for
    /// fields that go on across the borders of chunks, such as noise.
    pub seed: u64,
    /// Its values, in the order of [`StageDef::values`].
    pub values: Vec<f32>,
}

/// The ground of one block column: what the engine's land is there, without
/// what any stage wrote on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ground {
    /// The height of the surface block.
    pub height: i64,
    /// The column's biome; `None` in a land without biomes.
    pub biome: Option<BiomeId>,
    /// The height of the top block of the water over the column; `None` where
    /// there is none.
    pub water: Option<i64>,
    /// The block at `height`: the top of the ground, which is the bed where
    /// there is water.
    pub surface: BlockId,
}

/// A [`Ground`] as it crosses: see [`ChunkGround`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Column {
    height: i32,
    /// [`NO_WATER`] for none.
    water: i32,
    /// [`NO_BIOME`] for none.
    biome: u16,
    surface: u16,
}

const NO_WATER: i32 = i32::MIN;
const NO_BIOME: u16 = u16::MAX;

/// The ground of the 32×32 block columns of a chunk column, which
/// [`StageChunk::chunk_ground`] gives.
#[derive(Clone, PartialEq, Eq)]
pub struct ChunkGround {
    /// [`COLUMNS`] of them, x fastest, then z.
    columns: Box<[Column]>,
}

impl fmt::Debug for ChunkGround {
    // Not the columns: there are 1024.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChunkGround").finish_non_exhaustive()
    }
}

impl ChunkGround {
    /// The bytes of one column.
    const COLUMN_BYTES: usize = 12;
    /// The bytes of all of them.
    pub(crate) const BYTES: usize = COLUMNS * Self::COLUMN_BYTES;

    /// The ground whose block column at local `(x, z)` is `column(x, z)`, for
    /// the engine and for tests of a stage.
    ///
    /// It holds heights as `i32`, which every ground of the engine fits: one
    /// beyond it is brought to the nearest. The biome of index 65 535, which no
    /// world has, would read as none.
    pub fn new(mut column: impl FnMut(u8, u8) -> Ground) -> Self {
        let narrow = |height: i64, lowest: i32| {
            // In range by the clamp.
            height.clamp(lowest.into(), i32::MAX.into()) as i32
        };
        let side = CHUNK_SIZE as u8;
        let columns = (0..side)
            .flat_map(|z| (0..side).map(move |x| (x, z)))
            .map(|(x, z)| {
                let ground = column(x, z);
                Column {
                    height: narrow(ground.height, i32::MIN),
                    water: ground
                        .water
                        .map_or(NO_WATER, |water| narrow(water, NO_WATER + 1)),
                    biome: ground.biome.map_or(NO_BIOME, |BiomeId(biome)| biome),
                    // Made from a `u16`, so it fits.
                    surface: ground.surface.index() as u16,
                }
            })
            .collect();
        Self { columns }
    }

    /// The ground of the block column at local `(x, z)`.
    ///
    /// # Panics
    ///
    /// Panics if `x` or `z` is not below 32.
    pub fn at(&self, x: u8, z: u8) -> Ground {
        let (x, z) = (usize::from(x), usize::from(z));
        // An `x` too large would read another column.
        assert!(x < SIDE && z < SIDE, "({x}, {z}) is not in a chunk");
        let column = self.columns[z * SIDE + x];
        Ground {
            height: column.height.into(),
            biome: (column.biome != NO_BIOME).then_some(BiomeId(column.biome)),
            water: (column.water != NO_WATER).then_some(column.water.into()),
            surface: BlockId::new(column.surface),
        }
    }

    /// Appends the columns to `out`, [`BYTES`](Self::BYTES) in all.
    pub(crate) fn write(&self, out: &mut Vec<u8>) {
        out.reserve(Self::BYTES);
        for column in &self.columns {
            out.extend_from_slice(&column.height.to_le_bytes());
            out.extend_from_slice(&column.water.to_le_bytes());
            out.extend_from_slice(&column.biome.to_le_bytes());
            out.extend_from_slice(&column.surface.to_le_bytes());
        }
    }

    /// What [`write`](Self::write) appended, given those bytes alone.
    pub(crate) fn from_bytes(bytes: &[u8]) -> Self {
        debug_assert_eq!(bytes.len(), Self::BYTES);
        let columns = bytes
            .as_chunks::<{ Self::COLUMN_BYTES }>()
            .0
            .iter()
            .map(|&[h0, h1, h2, h3, w0, w1, w2, w3, b0, b1, s0, s1]| Column {
                height: i32::from_le_bytes([h0, h1, h2, h3]),
                water: i32::from_le_bytes([w0, w1, w2, w3]),
                biome: u16::from_le_bytes([b0, b1]),
                surface: u16::from_le_bytes([s0, s1]),
            })
            .collect();
        Self { columns }
    }
}

/// What a stage may ask the engine about the chunk it is given, which the
/// engine implements and [`StageChunk`] calls.
pub trait StageHost {
    /// Writes the chunk's blocks as they were given to the stage into `out`, in
    /// place of what it held: 65 536 bytes, in the order the module's docs
    /// give.
    fn blocks(&self, out: &mut Vec<u8>);

    /// [`StageChunk::ground`].
    fn ground(&self, x: i64, z: i64) -> Option<Ground>;

    /// [`StageChunk::chunk_ground`].
    fn chunk_ground(&self, cx: i64, cz: i64) -> Option<ChunkGround>;
}

/// What a stage made of its chunk: what [`StageChunk::into_reply`] gives and a
/// module sends back.
#[derive(Clone, PartialEq, Eq)]
pub enum StageReply {
    /// It wrote nothing.
    Untouched,
    /// Every block is this one.
    Filled(BlockId),
    /// Every block, as its 65 536 bytes.
    Blocks(Vec<u8>),
}

impl fmt::Debug for StageReply {
    // Not the blocks: there are 32 768.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Untouched => f.write_str("Untouched"),
            Self::Filled(id) => f.debug_tuple("Filled").field(id).finish(),
            Self::Blocks(_) => f.debug_tuple("Blocks").finish_non_exhaustive(),
        }
    }
}

/// The blocks a [`StageChunk`] holds.
enum Blocks {
    /// All one: no bytes are needed.
    One(BlockId),
    /// Not all one, as the stage was given them, and not asked for yet.
    Given,
    /// Their bytes, [`CHUNK_BYTES`] of them.
    Bytes(Vec<u8>),
}

/// Where the bytes of the block at `local` start.
fn offset(local: LocalPos) -> usize {
    let [x, y, z] = [local.x(), local.y(), local.z()].map(usize::from);
    2 * (x + SIDE * (z + SIDE * y))
}

/// The id as its two bytes.
fn id_bytes(id: BlockId) -> [u8; 2] {
    // Made from a `u16`, so it fits.
    (id.index() as u16).to_le_bytes()
}

/// A chunk in the hands of a stage: the blocks that the land and earlier stages
/// wrote, which it reads and writes, and the ground around it.
///
/// A stage writes only in its own chunk. What goes on beyond, such as an island
/// across a border, is worked out again in each chunk, from the seeds and the
/// place.
pub struct StageChunk<'a> {
    host: &'a dyn StageHost,
    position: ChunkPos,
    seed: u64,
    blocks: Blocks,
    /// Whether the stage changed a block.
    changed: bool,
}

impl fmt::Debug for StageChunk<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StageChunk")
            .field("position", &self.position)
            .field("seed", &self.seed)
            .field("uniform", &self.uniform())
            .field("changed", &self.changed)
            .finish_non_exhaustive()
    }
}

impl<'a> StageChunk<'a> {
    /// The chunk at `position`, for a stage whose seed there is `seed`, over
    /// `host`: what the engine hands to [`Stages::run`]. `uniform` is the one
    /// block the chunk is made of, if it is.
    pub fn new(
        host: &'a dyn StageHost,
        position: ChunkPos,
        seed: u64,
        uniform: Option<BlockId>,
    ) -> Self {
        Self {
            host,
            position,
            seed,
            blocks: uniform.map_or(Blocks::Given, Blocks::One),
            changed: false,
        }
    }

    /// Which chunk it is.
    pub fn position(&self) -> ChunkPos {
        self.position
    }

    /// The stage's seed for this chunk, from [`StageStart::seed`] and the
    /// position: for choices made inside one chunk.
    pub fn seed(&self) -> u64 {
        self.seed
    }

    /// The one block the chunk was given as or last filled with; `None` if it
    /// was given with several, or once [`set`](Self::set) wrote another. Asking
    /// costs nothing, so a stage that writes over air alone asks this before
    /// any block.
    pub fn uniform(&self) -> Option<BlockId> {
        match self.blocks {
            Blocks::One(id) => Some(id),
            Blocks::Given | Blocks::Bytes(_) => None,
        }
    }

    /// The block at `local`, as the stage has it now. The first `get` or `set`
    /// of a chunk that is not one block has the engine send all of them.
    pub fn get(&mut self, local: LocalPos) -> BlockId {
        if let Blocks::One(id) = self.blocks {
            return id;
        }
        let at = offset(local);
        let bytes = self.bytes();
        BlockId::new(u16::from_le_bytes([bytes[at], bytes[at + 1]]))
    }

    /// Writes `id` at `local`. An id that no block has fails the stage once it
    /// is done, and the game is then paused.
    pub fn set(&mut self, local: LocalPos, id: BlockId) {
        if self.uniform() == Some(id) {
            return;
        }
        let at = offset(local);
        let new = id_bytes(id);
        let old = &mut self.bytes()[at..at + 2];
        if old != new {
            old.copy_from_slice(&new);
            self.changed = true;
        }
    }

    /// Writes `id` at every position, and asks for no block.
    pub fn fill(&mut self, id: BlockId) {
        self.changed |= self.uniform() != Some(id);
        self.blocks = Blocks::One(id);
    }

    /// The ground of the block column `(x, z)`, in blocks, anywhere in the
    /// world, without what any stage wrote on it. `None` with
    /// [`Land::Empty`](crate::Land::Empty), which has none.
    pub fn ground(&self, x: i64, z: i64) -> Option<Ground> {
        self.host.ground(x, z)
    }

    /// The ground of the chunk column `(cx, cz)`, in chunks, as
    /// [`ground`](Self::ground) gives it: cheaper for more than a few block
    /// columns. `None` with [`Land::Empty`](crate::Land::Empty), and for a
    /// chunk column outside the world ([`ChunkPos::MIN`]..=[`ChunkPos::MAX`]).
    pub fn chunk_ground(&self, cx: i64, cz: i64) -> Option<ChunkGround> {
        self.host.chunk_ground(cx, cz)
    }

    /// What the stage made of the chunk, once [`Stages::run`] has returned.
    pub fn into_reply(self) -> StageReply {
        match self.blocks {
            _ if !self.changed => StageReply::Untouched,
            Blocks::One(id) => StageReply::Filled(id),
            Blocks::Bytes(bytes) => StageReply::Blocks(bytes),
            Blocks::Given => unreachable!("a write has the blocks or makes them one"),
        }
    }

    /// The bytes of the blocks, which are made or asked for first if they are
    /// not here.
    ///
    /// # Panics
    ///
    /// If the host gives another number of bytes than a chunk has: it is the
    /// engine, so the two sides disagree.
    fn bytes(&mut self) -> &mut Vec<u8> {
        match self.blocks {
            Blocks::Bytes(_) => {}
            Blocks::One(id) => {
                self.blocks = Blocks::Bytes(id_bytes(id).repeat(CHUNK_BYTES / 2));
            }
            Blocks::Given => {
                let mut bytes = Vec::new();
                self.host.blocks(&mut bytes);
                assert_eq!(bytes.len(), CHUNK_BYTES, "the blocks of a chunk");
                self.blocks = Blocks::Bytes(bytes);
            }
        }
        let Blocks::Bytes(bytes) = &mut self.blocks else {
            unreachable!("just made so");
        };
        bytes
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    /// A host whose chunk holds the index of each block, and which counts how
    /// often it is asked for them.
    #[derive(Default)]
    struct Counting(Cell<u32>);

    impl StageHost for Counting {
        fn blocks(&self, out: &mut Vec<u8>) {
            self.0.set(self.0.get() + 1);
            out.clear();
            out.extend((0..32_768_u16).flat_map(u16::to_le_bytes));
        }

        fn ground(&self, _: i64, _: i64) -> Option<Ground> {
            None
        }

        fn chunk_ground(&self, _: i64, _: i64) -> Option<ChunkGround> {
            None
        }
    }

    fn local(x: u8, y: u8, z: u8) -> LocalPos {
        LocalPos::new(x, y, z).expect("in range")
    }

    fn chunk(host: &Counting, uniform: Option<BlockId>) -> StageChunk<'_> {
        let position = ChunkPos::new(0, 0, 0).expect("in range");
        StageChunk::new(host, position, 0, uniform)
    }

    const A: BlockId = BlockId::new(0x0102);
    const B: BlockId = BlockId::new(3);

    #[test]
    fn a_chunk_of_one_block_is_read_and_written_without_asking() {
        let host = Counting::default();
        let mut c = chunk(&host, Some(A));
        assert_eq!((c.uniform(), c.get(local(31, 31, 31))), (Some(A), A));
        // Writing what is there changes nothing.
        c.set(local(0, 0, 0), A);
        c.fill(A);
        assert_eq!(c.uniform(), Some(A));
        assert_eq!(c.into_reply(), StageReply::Untouched);

        let mut c = chunk(&host, Some(A));
        c.set(local(1, 2, 3), B);
        assert_eq!(c.uniform(), None);
        assert_eq!(c.get(local(1, 2, 3)), B);
        assert_eq!(c.get(local(3, 2, 1)), A);
        let StageReply::Blocks(bytes) = c.into_reply() else {
            panic!("blocks");
        };
        let mut wanted = [2, 1].repeat(32_768);
        // x fastest, then z, then y.
        let at = 2 * (1 + 32 * 3 + 1024 * 2);
        wanted[at..at + 2].copy_from_slice(&[3, 0]);
        assert!(bytes == wanted);
        assert_eq!(host.0.get(), 0);
    }

    #[test]
    fn a_mixed_chunk_is_asked_for_once_and_only_to_look_at_a_block() {
        let host = Counting::default();
        let c = chunk(&host, None);
        assert_eq!(c.uniform(), None);
        assert_eq!(c.into_reply(), StageReply::Untouched);
        let mut c = chunk(&host, None);
        c.fill(B);
        assert_eq!((c.uniform(), c.get(local(5, 5, 5))), (Some(B), B));
        assert_eq!(c.into_reply(), StageReply::Filled(B));
        assert_eq!(host.0.get(), 0);

        let mut c = chunk(&host, None);
        assert_eq!(c.get(local(31, 31, 31)).index(), 32_767);
        assert_eq!(c.get(local(0, 0, 1)).index(), 32);
        // What is there already.
        c.set(local(0, 0, 1), BlockId::new(32));
        assert_eq!(host.0.get(), 1);
        assert_eq!(c.into_reply(), StageReply::Untouched);

        let mut c = chunk(&host, None);
        c.set(local(0, 0, 0), B);
        assert_eq!(host.0.get(), 2);
        assert_eq!(
            (c.get(local(0, 0, 0)), c.get(local(4, 0, 0)).index()),
            (B, 4)
        );
        assert!(matches!(c.into_reply(), StageReply::Blocks(_)));
    }

    #[test]
    fn a_fill_after_a_write_makes_one_block_again() {
        let host = Counting::default();
        let mut c = chunk(&host, Some(A));
        c.set(local(0, 0, 0), B);
        c.fill(A);
        assert_eq!(c.uniform(), Some(A));
        assert_eq!(c.into_reply(), StageReply::Filled(A));
    }

    #[test]
    fn a_chunk_s_ground_gives_back_each_column() {
        let of = |x: u8, z: u8| Ground {
            height: -i64::from(x),
            biome: (x < 5).then_some(BiomeId::new(z.into())),
            water: (z > 5).then_some(0),
            surface: BlockId::new(x.into()),
        };
        let ground = ChunkGround::new(of);
        for z in 0..32 {
            for x in 0..32 {
                assert_eq!(ground.at(x, z), of(x, z));
            }
        }
        let far = ChunkGround::new(|_, _| Ground {
            height: i64::MAX,
            water: Some(i64::MIN),
            ..of(0, 0)
        });
        let far = far.at(0, 0);
        assert_eq!(far.height, i32::MAX.into());
        assert_eq!(far.water, Some(i64::from(i32::MIN) + 1));
    }

    #[test]
    #[should_panic(expected = "(32, 0) is not in a chunk")]
    fn a_column_outside_the_chunk_is_refused() {
        let ground = Ground {
            height: 0,
            biome: None,
            water: None,
            surface: A,
        };
        ChunkGround::new(|_, _| ground).at(32, 0);
    }
}
