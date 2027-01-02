//! Stages of generation that a game writes: what it declares and asks for, the
//! code that runs, and what that code sees (ADR 0055, 0056, 0057, 0059, 0060).
//!
//! A game declares each with [`Setup::stage`](crate::Setup::stage), lists the
//! ones it wants in [`WorldGenDef::stages`](crate::WorldGenDef::stages) and
//! gives the code as a [`Stages`] by [`Game::stages`](crate::Game::stages). The
//! engine copies that for the threads that make chunks and hands each copy one
//! thing at a time, a thin type over a trait of the engine's, as
//! [`World`](crate::World) is over [`Host`](crate::Host):
//!
//! | To | It gets | Over | It may ask for |
//! |---|---|---|---|
//! | plan a region of its map | [`MapRegion`] | [`MapHost`] | the engine's land |
//! | shape the ground of a chunk column | [`ShapeColumn`] | [`ShapeHost`] | that ground, its map |
//! | write a chunk | [`StageChunk`] | [`StageHost`] | the blocks, the shaped ground, its map |
//!
//! They come in that order, and nothing asks for what comes after it, so that no
//! stage ever waits for itself.
//!
//! A chunk crosses as its 65 536 bytes: the ids as little-endian `u16`, x
//! fastest, then z, then y. [`StageChunk`] holds it so, and asks for it only if
//! the stage looks at a block of a chunk that is not all one. What may be large
//! is asked for in pieces, which the thin types put together: a grid of ground in
//! [`Grid`]s of at most 4096 columns, and a region in [`MapPart`]s.

use std::cell::OnceCell;
use std::fmt;

use crate::{BlockId, CHUNK_SIZE, ChunkPos, LocalPos};

/// Block columns on a side of a chunk.
const SIDE: usize = CHUNK_SIZE as usize;

/// The bytes of a chunk's blocks: an id of two for each of the 32³.
pub(crate) const CHUNK_BYTES: usize = 2 * SIDE * SIDE * SIDE;

/// Block columns in a chunk column.
pub(crate) const COLUMNS: usize = SIDE * SIDE;

/// The most block columns [`MapHost::grounds`] is asked for at once: 48 KB as
/// they cross (the plan of M23b).
pub(crate) const MAX_GRID: u32 = 4096;

/// The most bytes of a [`MapPart`], as many as a chunk's blocks (the plan of
/// M23b): a module has room for that much anyway, and most regions fit in one.
pub(crate) const MAX_PART: usize = 65_536;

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
///
/// The default has neither a map nor a say in the ground; its name is empty, so
/// it cannot be declared as it is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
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
    /// The side of the square regions of the stage's map, in chunks: a power of
    /// two from 1 to 256. `None` for a stage without one ([`Stages::map`]).
    ///
    /// No save has it: [`version`](Self::version) speaks for what the map holds
    /// too.
    pub map: Option<u16>,
    /// The most blocks the stage moves the ground by, up or down, from 0 to 256;
    /// what goes beyond is brought to that. `None` for a stage that leaves the
    /// ground alone ([`Stages::shape`]). It widens the heights in which every
    /// chunk is looked at, so the least that does is best.
    ///
    /// As [`map`](Self::map), it is in no save.
    pub ground: Option<u16>,
}

/// Where among the engine's stages one of the game's runs. It is of the blocks
/// alone: the ground is shaped before all of them, by the stages in the order
/// they run.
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
/// The engine runs copies of it on the threads that make chunks, apart from the
/// tick. It may hold what `init` learned, such as block ids, but never the state
/// of the game: what a stage writes, shapes or plans depends on the definition
/// and the place alone. Chunks, chunk columns and regions come in any order,
/// each to any copy, and the same one may be asked for again, so a copy may only
/// keep what it would work out again. To agree on every platform it must use no
/// math that differs between them, such as `f32::sin` (ADR 0019), and not
/// iterate over a hash map.
///
/// A thread may have up to three copies: while one waits for an answer, such as
/// the ground of a far column, a second may shape that column, and a third plan
/// the region of the map this needs. So what [`map`](Self::map) or
/// [`shape`](Self::shape) leaves in `self` may be missing in the copy that
/// [`run`](Self::run) is called on, on the same thread too: what a region holds
/// goes from one to the other as its bytes alone.
pub trait Stages: Send + 'static {
    /// Another one that does the same, for another thread or for one whose
    /// copies are all waiting for an answer.
    fn copy(&self) -> Box<dyn Stages>;

    /// Tells this copy the world it makes chunks of: before anything else of it,
    /// and again whenever that is another, or the same after another. What it
    /// kept of the last one no longer holds, since anything of the definition
    /// may have changed, the ground included.
    fn start(&mut self, world: &StageWorld);

    /// Writes what `stage` adds to `chunk`. Each stage listed for the world is
    /// run once on each chunk, in the order listed.
    fn run(&mut self, stage: StageId, chunk: &mut StageChunk<'_>);

    /// Plans one region of the map of `stage`, which declared one
    /// ([`StageDef::map`]): what one chunk cannot decide alone, such as a road
    /// between two villages (ADR 0059). The bytes are the game's own, at most
    /// 1 MiB, which fails the stage if passed; only this stage reads them, with
    /// [`StageChunk::map`] and [`ShapeColumn::map`].
    ///
    /// The engine asks for a region when a chunk first needs it, keeps the last
    /// ones, and may ask for one again. By default it is empty.
    fn map(&mut self, stage: StageId, region: &MapRegion<'_>) -> Vec<u8> {
        let _ = (stage, region);
        Vec::new()
    }

    /// Shapes the ground of one chunk column for `stage`, which declared that it
    /// does ([`StageDef::ground`]), before the engine lays its land on it (ADR
    /// 0060): with [`ShapeColumn::set`], and nothing for what stays as it is,
    /// which a stage should find out from its map before it reads the ground.
    ///
    /// The soil, the rock and the sea then follow the new ground, and the trees
    /// and every stage that runs are told it: a stage that only moves the ground
    /// writes no block. Not called with [`Land::Empty`](crate::Land::Empty),
    /// which has none. By default it changes nothing.
    fn shape(&mut self, stage: StageId, column: &mut ShapeColumn<'_>) {
        let _ = (stage, column);
    }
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

/// The ground of one block column, without the blocks any stage wrote on it:
/// that of the engine's land, and as the stages shaped it where who gives it
/// says so.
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

impl Column {
    const BYTES: usize = 12;

    /// A height beyond an `i32`, which no ground of the engine has, is brought to
    /// the nearest, and the biome 65 535, which no world has, reads as none.
    fn new(ground: &Ground) -> Self {
        let narrow = |height: i64, lowest: i32| {
            // In range by the clamp.
            height.clamp(lowest.into(), i32::MAX.into()) as i32
        };
        Self {
            height: narrow(ground.height, i32::MIN),
            water: ground
                .water
                .map_or(NO_WATER, |water| narrow(water, NO_WATER + 1)),
            biome: ground.biome.map_or(NO_BIOME, |BiomeId(biome)| biome),
            // Made from a `u16`, so it fits.
            surface: ground.surface.index() as u16,
        }
    }

    fn ground(self) -> Ground {
        Ground {
            height: self.height.into(),
            biome: (self.biome != NO_BIOME).then_some(BiomeId(self.biome)),
            water: (self.water != NO_WATER).then_some(self.water.into()),
            surface: BlockId::new(self.surface),
        }
    }

    /// Appends the [`BYTES`](Self::BYTES) of the column to `out`.
    fn write(self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.height.to_le_bytes());
        out.extend_from_slice(&self.water.to_le_bytes());
        out.extend_from_slice(&self.biome.to_le_bytes());
        out.extend_from_slice(&self.surface.to_le_bytes());
    }

    /// The columns that `bytes` holds; what is left at their end is no column.
    fn all(bytes: &[u8]) -> impl Iterator<Item = Self> {
        bytes.as_chunks::<{ Self::BYTES }>().0.iter().map(
            |&[h0, h1, h2, h3, w0, w1, w2, w3, b0, b1, s0, s1]| Self {
                height: i32::from_le_bytes([h0, h1, h2, h3]),
                water: i32::from_le_bytes([w0, w1, w2, w3]),
                biome: u16::from_le_bytes([b0, b1]),
                surface: u16::from_le_bytes([s0, s1]),
            },
        )
    }
}

/// The answer to [`MapHost::grounds`] as it crosses: each in the bytes it has in
/// a [`ChunkGround`], with no count.
pub(crate) struct Grounds(pub(crate) Vec<Ground>);

impl Grounds {
    /// The most bytes of one.
    pub(crate) const MAX_BYTES: usize = MAX_GRID as usize * Column::BYTES;

    pub(crate) fn write(&self, out: &mut Vec<u8>) {
        out.reserve(self.0.len() * Column::BYTES);
        for ground in &self.0 {
            Column::new(ground).write(out);
        }
    }

    /// What [`write`](Self::write) appended, given those bytes alone; `None` if
    /// they are not whole columns.
    pub(crate) fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let whole = bytes.len().is_multiple_of(Column::BYTES);
        whole.then(|| Self(Column::all(bytes).map(Column::ground).collect()))
    }
}

/// The ground of the 32×32 block columns of a chunk column, which
/// [`StageChunk::chunk_ground`] and [`ShapeHost::given`] give.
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
    /// The bytes of all the columns.
    pub(crate) const BYTES: usize = COLUMNS * Column::BYTES;

    /// The ground whose block column at local `(x, z)` is `column(x, z)`, for
    /// the engine and for tests of a stage.
    ///
    /// It holds heights as `i32`, which every ground of the engine fits: one
    /// beyond it is brought to the nearest. The biome of index 65 535, which no
    /// world has, would read as none.
    pub fn new(mut column: impl FnMut(u8, u8) -> Ground) -> Self {
        let side = CHUNK_SIZE as u8;
        let columns = (0..side)
            .flat_map(|z| (0..side).map(move |x| (x, z)))
            .map(|(x, z)| Column::new(&column(x, z)))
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
        self.columns[z * SIDE + x].ground()
    }

    /// Appends the columns to `out`, [`BYTES`](Self::BYTES) in all.
    pub(crate) fn write(&self, out: &mut Vec<u8>) {
        out.reserve(Self::BYTES);
        for column in &self.columns {
            column.write(out);
        }
    }

    /// What [`write`](Self::write) appended, given those bytes alone.
    pub(crate) fn from_bytes(bytes: &[u8]) -> Self {
        debug_assert_eq!(bytes.len(), Self::BYTES);
        Self {
            columns: Column::all(bytes).collect(),
        }
    }
}

/// A piece of a region of a stage's map, which [`StageHost::map`] and
/// [`ShapeHost::map`] give: a region may have 1 MiB, and a module has to make
/// room for an answer before it asks.
#[derive(Clone, PartialEq, Eq)]
pub struct MapPart {
    /// The bytes of the whole region.
    pub len: u32,
    /// Those of the piece, at most 65 536.
    pub bytes: Vec<u8>,
}

impl fmt::Debug for MapPart {
    // Not the bytes: there may be 65 536.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MapPart")
            .field("len", &self.len)
            .field("part", &self.bytes.len())
            .finish()
    }
}

impl MapPart {
    /// As many bytes as a piece has, or as there are, of `region` from `from` on:
    /// none from its end on.
    ///
    /// # Panics
    ///
    /// Panics if `region` has more than `u32::MAX` bytes: the engine takes none
    /// above 1 MiB.
    pub fn new(region: &[u8], from: u32) -> Self {
        let rest = region.get(from as usize..).unwrap_or_default();
        Self {
            len: u32::try_from(region.len()).expect("a region has at most 1 MiB"),
            bytes: rest[..rest.len().min(MAX_PART)].to_vec(),
        }
    }

    /// The whole region whose piece from a byte on is `part` of that byte.
    ///
    /// # Panics
    ///
    /// If a piece before the end is empty: the engine gives them, so the two
    /// sides disagree.
    fn join(part: impl Fn(u32) -> Option<Self>) -> Option<Vec<u8>> {
        let Self { len, mut bytes } = part(0)?;
        while bytes.len() < len as usize {
            // Below `len`, so it fits.
            let next = part(bytes.len() as u32)?.bytes;
            assert!(!next.is_empty(), "a region ends before its length");
            bytes.reserve_exact(len as usize - bytes.len());
            bytes.extend_from_slice(&next);
        }
        Some(bytes)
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

    /// The [`MapPart`] from the byte `from` on of what [`StageChunk::map`] gives.
    fn map(&self, dx: i32, dz: i32, from: u32) -> Option<MapPart>;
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
    /// world: the engine's land as every stage that shapes it left it
    /// ([`Stages::shape`]), this one and those that run later included, since
    /// the land was laid on that. The blocks stages wrote are not in it.
    ///
    /// `None` with [`Land::Empty`](crate::Land::Empty), which has none. It may
    /// also mean that another stage failed to shape that column: the engine then
    /// pauses the game with that stage's name, whatever this one makes of its
    /// chunk. So take it for no ground and never panic on it, which in a linked
    /// game would end the program before the engine can say why.
    pub fn ground(&self, x: i64, z: i64) -> Option<Ground> {
        self.host.ground(x, z)
    }

    /// The ground of the chunk column `(cx, cz)`, in chunks, as
    /// [`ground`](Self::ground) gives it: cheaper for more than a few block
    /// columns. `None` as there, and for a chunk column outside the world
    /// ([`ChunkPos::MIN`]..=[`ChunkPos::MAX`]).
    pub fn chunk_ground(&self, cx: i64, cz: i64) -> Option<ChunkGround> {
        self.host.chunk_ground(cx, cz)
    }

    /// The region of this stage's map `dx` and `dz` regions away from the one
    /// the chunk is in, as [`Stages::map`] made it. That of the chunk itself,
    /// `(0, 0)`, is there before the stage runs; another may have to be made.
    ///
    /// `None` if the stage declared no map ([`StageDef::map`]), and outside the
    /// world. It may also mean that the region could not be made: as for
    /// [`ground`](Self::ground), the engine then reports that, and the stage
    /// must not panic on it.
    pub fn map(&self, dx: i32, dz: i32) -> Option<Vec<u8>> {
        MapPart::join(|from| self.host.map(dx, dz, from))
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

/// A rectangle of block columns some way apart, for [`MapRegion::grounds`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grid {
    /// The x of the first column, in blocks: the lowest one.
    pub x: i64,
    /// Its z.
    pub z: i64,
    /// The blocks from a column to the next, along both axes.
    pub step: u32,
    /// The columns along x.
    pub columns: u32,
    /// The rows, along z.
    pub rows: u32,
}

/// `step` times `index` blocks after `first`, or the last block there is.
fn after(first: i64, step: u32, index: u32) -> i64 {
    let at = i128::from(first) + i128::from(step) * i128::from(index);
    // At or above `first`, so only the upper end can be passed.
    at.min(i64::MAX.into()) as i64
}

impl Grid {
    /// How many columns it has.
    pub(crate) fn len(self) -> u64 {
        u64::from(self.columns) * u64::from(self.rows)
    }

    /// The x and z of every column, in the order [`MapRegion::grounds`] gives
    /// their ground: x fastest, then z. One beyond an `i64` is at its end.
    pub fn positions(self) -> impl Iterator<Item = [i64; 2]> {
        (0..self.rows).flat_map(move |row| {
            let z = after(self.z, self.step, row);
            (0..self.columns).map(move |column| [after(self.x, self.step, column), z])
        })
    }

    /// Grids of at most [`MAX_GRID`] columns whose positions, one grid after the
    /// other, are those of this one: as many whole rows as fit or, if one does
    /// not, pieces of a row.
    fn parts(self) -> impl Iterator<Item = Self> {
        let columns = self.columns.clamp(1, MAX_GRID);
        let rows = MAX_GRID / columns;
        let cut = |len: u32, by: u32| {
            (0..len)
                .step_by(by as usize)
                .map(move |first| (first, by.min(len - first)))
        };
        cut(self.rows, rows).flat_map(move |(row, rows)| {
            cut(self.columns, columns).map(move |(column, columns)| Self {
                x: after(self.x, self.step, column),
                z: after(self.z, self.step, row),
                columns,
                rows,
                ..self
            })
        })
    }
}

/// What a stage may ask the engine while it plans a region of its map, which the
/// engine implements and [`MapRegion`] calls.
pub trait MapHost {
    /// [`MapRegion::grounds`] of at most 4096 columns, one for each of
    /// [`Grid::positions`].
    fn grounds(&self, grid: &Grid) -> Option<Vec<Ground>>;
}

/// A region of a stage's map, for [`Stages::map`] to plan: where it is, and the
/// engine's land, there and anywhere else.
///
/// The land is told as the engine makes it, without what any stage made of its
/// shape or wrote on it: no region waits for another.
pub struct MapRegion<'a> {
    host: &'a dyn MapHost,
    position: [i64; 2],
    /// In blocks.
    side: i64,
}

impl fmt::Debug for MapRegion<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MapRegion")
            .field("position", &self.position)
            .field("side", &self.side)
            .finish_non_exhaustive()
    }
}

impl<'a> MapRegion<'a> {
    /// The region at `position`, of `side` chunks a side, over `host`: what the
    /// engine hands to [`Stages::map`].
    pub fn new(host: &'a dyn MapHost, position: [i64; 2], side: u16) -> Self {
        Self {
            host,
            position,
            side: i64::from(side) * i64::from(CHUNK_SIZE),
        }
    }

    /// The region's x and z, in regions. Draws made for a region come from this
    /// and the stage's seed ([`StageStart::seed`]).
    pub fn position(&self) -> [i64; 2] {
        self.position
    }

    /// The x and z of its first block column: the lowest ones.
    pub fn origin(&self) -> [i64; 2] {
        // Regions end where the world does, whose blocks fit.
        self.position.map(|position| position * self.side)
    }

    /// Blocks on a side of it.
    pub fn side(&self) -> i64 {
        self.side
    }

    /// The ground of the engine's land at the block column `(x, z)`, anywhere in
    /// the world. `None` with [`Land::Empty`](crate::Land::Empty), which has
    /// none. [`grounds`](Self::grounds) is cheaper for more than a few.
    pub fn ground(&self, x: i64, z: i64) -> Option<Ground> {
        self.grounds(&Grid {
            x,
            z,
            step: 1,
            columns: 1,
            rows: 1,
        })?
        .pop()
    }

    /// The ground of every column of `grid`, in the order of
    /// [`Grid::positions`], as [`ground`](Self::ground) gives it. A grid of no
    /// column gives an empty list. More than 4096 columns take several calls of
    /// the engine, so nothing is gained by asking for less at a time.
    ///
    /// # Panics
    ///
    /// If the host gives another number of columns than a grid has: it is the
    /// engine, so the two sides disagree.
    pub fn grounds(&self, grid: &Grid) -> Option<Vec<Ground>> {
        let mut grounds = Vec::new();
        for part in grid.parts() {
            let mut given = self.host.grounds(&part)?;
            assert_eq!(given.len() as u64, part.len(), "the columns of a grid");
            grounds.append(&mut given);
        }
        Some(grounds)
    }
}

/// What a stage may ask the engine about the chunk column whose ground it
/// shapes, which the engine implements and [`ShapeColumn`] calls.
pub trait ShapeHost {
    /// The ground of the column as the stages before this one left it.
    fn given(&self) -> ChunkGround;

    /// The [`MapPart`] from the byte `from` on of what [`ShapeColumn::map`] gives.
    fn map(&self, dx: i32, dz: i32, from: u32) -> Option<MapPart>;
}

/// The height a stage set for a block column, and the top block it named or
/// `None` for the land's own.
type SetColumn = (i32, Option<BlockId>);

/// What a stage made of the ground of a chunk column: what
/// [`ShapeColumn::into_reply`] gives and a module sends back.
#[derive(Clone, PartialEq, Eq)]
pub struct ShapeReply {
    /// [`COLUMNS`] of them, x fastest, then z, `None` for one it did not set;
    /// or none at all if it set nothing.
    columns: Box<[Option<SetColumn>]>,
}

impl fmt::Debug for ShapeReply {
    // Not the columns: there are 1024.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ShapeReply")
            .field("set", &self.set().count())
            .finish_non_exhaustive()
    }
}

impl ShapeReply {
    /// The bytes of a bit for each block column, the lowest of a byte first.
    const BITS: usize = COLUMNS / 8;
    /// Where the bits that say which columns name a top block start, and then the
    /// heights and the blocks, in the bytes of a reply that set something.
    const NAMED: usize = Self::BITS;
    const HEIGHTS: usize = Self::NAMED + Self::BITS;
    const SURFACES: usize = Self::HEIGHTS + 4 * COLUMNS;
    /// The bytes of a reply that set something, without the tag that says so.
    pub(crate) const BYTES: usize = Self::SURFACES + 2 * COLUMNS;

    /// Whether the stage set nothing.
    pub(crate) fn is_untouched(&self) -> bool {
        self.columns.is_empty()
    }

    /// The reply of a stage that set nothing.
    pub(crate) fn untouched() -> Self {
        Self {
            columns: Box::default(),
        }
    }

    /// Appends the [`BYTES`](Self::BYTES) of one that set something to `out`.
    pub(crate) fn write(&self, out: &mut Vec<u8>) {
        let first = out.len();
        out.resize(first + Self::BYTES, 0);
        let bytes = &mut out[first..];
        for (index, set) in self.columns.iter().enumerate() {
            let Some((height, surface)) = *set else {
                continue;
            };
            let bit = 1 << (index % 8);
            bytes[index / 8] |= bit;
            bytes[Self::HEIGHTS + 4 * index..][..4].copy_from_slice(&height.to_le_bytes());
            if let Some(surface) = surface {
                bytes[Self::NAMED + index / 8] |= bit;
                bytes[Self::SURFACES + 2 * index..][..2].copy_from_slice(&id_bytes(surface));
            }
        }
    }

    /// What [`write`](Self::write) appended, given [`BYTES`](Self::BYTES) bytes;
    /// `None` if there is a number, or a top block named, where it left none.
    pub(crate) fn from_bytes(bytes: &[u8]) -> Option<Self> {
        debug_assert_eq!(bytes.len(), Self::BYTES);
        let (heights, _) = bytes[Self::HEIGHTS..Self::SURFACES].as_chunks();
        let (surfaces, _) = bytes[Self::SURFACES..].as_chunks();
        let columns: Option<Box<_>> = (0..COLUMNS)
            .map(|index| {
                let has = |bits: usize| bytes[bits + index / 8] >> (index % 8) & 1 == 1;
                let height = i32::from_le_bytes(heights[index]);
                let surface = u16::from_le_bytes(surfaces[index]);
                match (has(0), has(Self::NAMED)) {
                    (true, true) => Some(Some((height, Some(BlockId::new(surface))))),
                    (true, false) if surface == 0 => Some(Some((height, None))),
                    (false, false) if height == 0 && surface == 0 => Some(None),
                    _ => None,
                }
            })
            .collect();
        Some(Self { columns: columns? })
    }

    /// The block columns it set: the local x and z, the height, and the top
    /// block it named, or `None` for the land's own.
    pub fn set(&self) -> impl Iterator<Item = ([u8; 2], i32, Option<BlockId>)> {
        self.columns.iter().enumerate().filter_map(|(index, set)| {
            let (height, surface) = (*set)?;
            // Both below 32.
            let at = [index % SIDE, index / SIDE].map(|local| local as u8);
            Some((at, height, surface))
        })
    }
}

/// A chunk column in the hands of a stage that shapes its ground
/// ([`Stages::shape`]): 32×32 block columns, each given with the height and the
/// top block that the stages before left.
///
/// A stage sees no other chunk column and no block. What goes on beyond, such as
/// a road, is in its map.
pub struct ShapeColumn<'a> {
    host: &'a dyn ShapeHost,
    position: [i64; 2],
    /// Asked for once, at the first look.
    given: OnceCell<ChunkGround>,
    /// As [`ShapeReply::columns`]: empty until the first `set`.
    columns: Box<[Option<SetColumn>]>,
}

impl fmt::Debug for ShapeColumn<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ShapeColumn")
            .field("position", &self.position)
            .field("changed", &!self.columns.is_empty())
            .finish_non_exhaustive()
    }
}

impl<'a> ShapeColumn<'a> {
    /// The chunk column at `position`, over `host`: what the engine hands to
    /// [`Stages::shape`].
    pub fn new(host: &'a dyn ShapeHost, position: [i64; 2]) -> Self {
        Self {
            host,
            position,
            given: OnceCell::new(),
            columns: Box::default(),
        }
    }

    /// Its x and z, in chunks.
    pub fn position(&self) -> [i64; 2] {
        self.position
    }

    /// The ground of the block column at local `(x, z)` as the stages before
    /// this one left it, or as the land has it: never what this one set. The
    /// first look has the engine work out the whole chunk column, so a stage
    /// that has nothing to do there should find out without one.
    ///
    /// # Panics
    ///
    /// Panics if `x` or `z` is not below 32.
    pub fn given(&self, x: u8, z: u8) -> Ground {
        self.given.get_or_init(|| self.host.given()).at(x, z)
    }

    /// Sets the block column at local `(x, z)`: the height of its top block, and
    /// that block, or `None` for the one the land has at that height, whatever an
    /// earlier stage named. What lies under it is the land's. The last `set` of a
    /// column counts, and one that is never set stays as it was given, its top
    /// block too.
    ///
    /// The engine brings the height to within [`StageDef::ground`] of the one
    /// given. `surface` may be any block the game declared, and
    /// [`BlockId::AIR`]; another id fails the stage once it is done, and the game
    /// is then paused.
    ///
    /// # Panics
    ///
    /// Panics if `x` or `z` is not below 32.
    pub fn set(&mut self, x: u8, z: u8, height: i64, surface: Option<BlockId>) {
        let (x, z) = (usize::from(x), usize::from(z));
        // An `x` too large would be another column.
        assert!(x < SIDE && z < SIDE, "({x}, {z}) is not in a chunk");
        if self.columns.is_empty() {
            self.columns = vec![None; COLUMNS].into();
        }
        // Here and not where it crosses, so that a linked game and a hosted one
        // agree; no ground is near the ends of an `i32`.
        let height = height.clamp(i32::MIN.into(), i32::MAX.into()) as i32;
        self.columns[z * SIDE + x] = Some((height, surface));
    }

    /// The region of this stage's map `dx` and `dz` regions away from the one
    /// the column is in, as [`StageChunk::map`] gives it, `None` included.
    pub fn map(&self, dx: i32, dz: i32) -> Option<Vec<u8>> {
        MapPart::join(|from| self.host.map(dx, dz, from))
    }

    /// What the stage made of the column, once [`Stages::shape`] has returned.
    pub fn into_reply(self) -> ShapeReply {
        ShapeReply {
            columns: self.columns,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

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

        fn map(&self, _: i32, _: i32, _: u32) -> Option<MapPart> {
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

    /// A land whose ground says where it is, which counts the calls and the
    /// columns of each.
    #[derive(Default)]
    struct Slope(RefCell<Vec<usize>>);

    /// The ground of [`Slope`] at `(x, z)`.
    fn slope(x: i64, z: i64) -> Ground {
        Ground {
            height: x,
            biome: None,
            water: Some(z),
            surface: A,
        }
    }

    impl MapHost for Slope {
        fn grounds(&self, grid: &Grid) -> Option<Vec<Ground>> {
            let grounds: Vec<_> = grid.positions().map(|[x, z]| slope(x, z)).collect();
            self.0.borrow_mut().push(grounds.len());
            Some(grounds)
        }
    }

    #[test]
    fn a_region_is_where_its_position_and_side_say() {
        let host = Slope::default();
        let region = MapRegion::new(&host, [-3, 2], 16);
        assert_eq!((region.position(), region.side()), ([-3, 2], 512));
        assert_eq!(region.origin(), [-1536, 1024]);
        assert_eq!(region.ground(-7, 9), Some(slope(-7, 9)));
        // The corners of the world, whose blocks are all of an `i64`.
        let first = [ChunkPos::MIN / 256; 2];
        assert_eq!(MapRegion::new(&host, first, 256).origin(), [i64::MIN; 2]);
        let last = [ChunkPos::MAX.div_euclid(256); 2];
        let origin = MapRegion::new(&host, last, 256).origin();
        assert_eq!(origin, [i64::MAX - 8191; 2]);
    }

    #[test]
    fn a_grid_is_asked_for_in_parts_and_comes_back_in_order() {
        for (columns, rows, calls) in [
            (3, 2, vec![6]),
            (64, 64, vec![4096]),
            // Rows of 100: 40 of them fit in a call.
            (100, 85, vec![4000, 4000, 500]),
            // A row that fits alone, and one that does not.
            (4096, 2, vec![4096, 4096]),
            (5000, 2, vec![4096, 904, 4096, 904]),
            (1, 4097, vec![4096, 1]),
            (0, 5, vec![]),
            (5, 0, vec![]),
        ] {
            let host = Slope::default();
            let grid = Grid {
                x: -40,
                z: 7,
                step: 3,
                columns,
                rows,
            };
            let all: Vec<Ground> = (0..i64::from(rows))
                .flat_map(|z| (0..i64::from(columns)).map(move |x| (x, z)))
                .map(|(x, z)| slope(3 * x - 40, 3 * z + 7))
                .collect();
            let found = MapRegion::new(&host, [0, 0], 1).grounds(&grid);
            assert!(found == Some(all), "{columns} by {rows}");
            assert_eq!(*host.0.borrow(), calls, "{columns} by {rows}");
        }
    }

    #[test]
    fn a_grid_beyond_the_world_stops_at_its_end() {
        let grid = Grid {
            x: i64::MAX - 5,
            z: i64::MIN,
            step: 4,
            columns: 3,
            rows: 2,
        };
        let (x, z) = (i64::MAX, i64::MIN);
        let row = |z| [[x - 5, z], [x - 1, z], [x, z]];
        let wanted = [row(z), row(z + 4)].concat();
        assert_eq!(grid.positions().collect::<Vec<_>>(), wanted);
        // The largest step and index there are.
        assert_eq!(after(0, u32::MAX, u32::MAX), i64::MAX);
        // One of several parts that begins past the end.
        let host = Slope::default();
        let wide = Grid {
            columns: 5000,
            rows: 1,
            ..grid
        };
        let found = MapRegion::new(&host, [0, 0], 1).grounds(&wide);
        let found = found.expect("a land");
        assert_eq!(found.len(), 5000);
        assert!(found[2..].iter().all(|ground| ground.height == x));
    }

    #[test]
    fn a_land_without_ground_gives_none_but_for_an_empty_grid() {
        struct Nothing;

        impl MapHost for Nothing {
            fn grounds(&self, _: &Grid) -> Option<Vec<Ground>> {
                None
            }
        }

        let region = MapRegion::new(&Nothing, [0, 0], 1);
        assert_eq!(region.ground(0, 0), None);
        let mut grid = Grid {
            x: 0,
            z: 0,
            step: 1,
            columns: 2,
            rows: 2,
        };
        assert_eq!(region.grounds(&grid), None);
        grid.rows = 0;
        assert_eq!(region.grounds(&grid), Some(Vec::new()));
    }

    /// The ground of [`slope`], which counts how often it is asked for.
    #[derive(Default)]
    struct Given(Cell<u32>);

    impl ShapeHost for Given {
        fn given(&self) -> ChunkGround {
            self.0.set(self.0.get() + 1);
            ChunkGround::new(|x, z| slope(x.into(), z.into()))
        }

        fn map(&self, dx: i32, dz: i32, from: u32) -> Option<MapPart> {
            (dx == 0).then(|| MapPart::new(&[dz as u8], from))
        }
    }

    #[test]
    fn a_column_is_given_once_and_keeps_what_was_set_last() {
        let host = Given::default();
        let column = ShapeColumn::new(&host, [-4, 5]);
        assert_eq!(column.position(), [-4, 5]);
        assert_eq!(column.map(0, 3), Some(vec![3]));
        assert_eq!(column.map(1, 3), None);
        assert_eq!(column.into_reply().set().count(), 0);
        assert_eq!(host.0.get(), 0, "no look at the ground");

        let mut column = ShapeColumn::new(&host, [0, 0]);
        column.set(3, 4, 90, Some(A));
        // What was given, not what was set.
        assert_eq!(column.given(3, 4), slope(3, 4));
        assert_eq!(column.given(31, 31), slope(31, 31));
        assert_eq!(host.0.get(), 1);
        // The same as given is set too, and so is a top block taken back.
        column.set(31, 0, 31, Some(BlockId::AIR));
        column.set(3, 4, 7, Some(B));
        column.set(3, 4, 8, None);
        column.set(0, 31, i64::MAX, None);
        column.set(1, 31, i64::MIN, Some(B));
        let set: Vec<_> = column.into_reply().set().collect();
        assert_eq!(
            set,
            [
                ([31, 0], 31, Some(BlockId::AIR)),
                ([3, 4], 8, None),
                ([0, 31], i32::MAX, None),
                ([1, 31], i32::MIN, Some(B)),
            ]
        );
    }

    #[test]
    #[should_panic(expected = "(32, 0) is not in a chunk")]
    fn a_column_outside_the_chunk_is_not_set() {
        ShapeColumn::new(&Given::default(), [0, 0]).set(32, 0, 1, None);
    }
}
