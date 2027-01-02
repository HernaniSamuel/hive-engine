//! The world streamed around a centre (ADR 0025): the request a game makes
//! with [`World::stream`](crate::World::stream), which chunks are loaded, the
//! edits of each terrain (ADR 0031), and the jobs that generate or decode the
//! others, one chunk each (ADR 0020).
//!
//! The edits live in a [`Save`], which the [`World`](crate::World) owns and
//! hands in. A chunk the game wrote to is *unsaved*, held only by the world,
//! until it is encoded into the `Save` under the terrain it was loaded with:
//! when it unloads, when a result replaces it, and when the world is saved.
//!
//! An order (ADR 0045) that reaches chunks that are not loaded leaves them
//! *owed* it, under the requested terrain. Such a chunk has a job like any
//! other, wanted or not, and gets the orders when its result is taken: it then
//! comes into the world or, if it is out of reach or of a terrain no longer
//! requested, goes straight into the `Save`. No chunk loaded with a terrain is
//! owed an order in it.
//!
//! A stage of the game's may fail on a chunk (ADR 0056): nothing of it is
//! stored, what it is owed stays owed, and nothing more is submitted, while the
//! simulation pauses the game for it ([`Streaming::stage_error`]).
//!
//! A reload of the game brings other code for its stages
//! ([`Streaming::set_stages`], ADR 0057), which a save does not tell from the
//! old one if the stages kept their versions. What the new code declares goes
//! over to it: the request and the orders owed, with the next revision. That
//! revision is then the request's *floor*, and a chunk of its terrain is
//! *current* ([`Request::is_current`]) if it was made from the floor on, or is
//! edited, which is kept whole. One that is not current stays in view until it
//! is made again, as one of another terrain does. What the new code does not
//! declare keeps the old source, which goes on making it; that one's errors
//! never pause the game.
//!
//! Nothing here reads a clock. *What* a chunk holds depends only on the
//! request and on the edits; *when* it arrives depends on the machine, since it
//! arrives when its job is done.

use std::cell::RefCell;
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use hive_api::{MAX_STREAM_RADIUS, Place, StreamArea, StreamError};
use hive_jobs::{Finished, JobGroup, Jobs, PortableJob};
use hive_persistence::{Save, Setting, TerrainId, TerrainRecord};
use hive_world::{BlockId, BlockRegistry, Chunk, ChunkBlocks, ChunkPos, Fill};
use hive_worldgen::{
    BiomeLayout, Crown, CrownShape, GENERATOR_VERSION, Generator, HighGround, Land, Sea,
    StageError, TerrainDef, Tree, Trees,
};

use crate::convert;
use crate::stages::{self, ListedStage, Terrain, WorldStages};

// The cases whose chunks are pinned (ADR 0019): a generation job sent as bytes
// must give them too.
#[cfg(test)]
#[path = "../../hive-worldgen/tests/fingerprint/mod.rs"]
mod fingerprint;

/// The mixed chunks a tick takes into the world, at most: about 21 µs each to
/// store (the M8b plan's prototype), so 1.3 ms. A chunk of a single block,
/// air included, is free and does not count.
const MIXED_CHUNKS_PER_TICK: usize = 64;

/// The chunks being generated, at most, results that wait to be taken included:
/// the 9200 of view distance 12 then load in at least 36 ticks on native. A
/// change of request costs at most these.
const MAX_GENERATING: usize = 256;

/// The owed chunks being generated, at most: half of [`MAX_GENERATING`], so
/// that the terrain around the player goes on arriving whatever is owed (ADR
/// 0045).
const MAX_OWED_GENERATING: usize = MAX_GENERATING / 2;

/// What a result of an owed chunk counts, stored or not, towards the
/// [`MIXED_CHUNKS_PER_TICK`]: applying its orders costs about 80 µs, against
/// 21 to store a chunk (the M18 plan's prototype).
const OWED_COST: usize = 4;

/// The chunks a tick unloads, at least, of those that wait to leave (ADR
/// 0044): a step of the centre at view distance 12 makes some 500 wait, so it
/// is spread over several ticks (the M17 plan's prototype). The simulation
/// reads no clock, so the share is a count.
const LEAVING_PER_TICK: usize = 64;

/// A tick unloads this fraction of those that wait, if that is more than
/// [`LEAVING_PER_TICK`] (ADR 0044): a long queue, as after a jump, empties fast,
/// and one that grows cannot outrun its share for ever.
const LEAVING_SHARE: usize = 8;

/// The entries the log of streamed chunks keeps, the newest: a reader further
/// behind looks at every chunk. More than the 24 400 chunks loaded at view
/// distance 16, so that a jump, which makes all of them leave and as many
/// arrive over some ticks, does not overrun a reader that takes its share each
/// frame (ADR 0044). At most 0.8 MB, allocated as the log grows.
const STREAMED_LOG_LENGTH: usize = 32_768;

/// The entries the log of written chunks keeps, the newest: the reader takes
/// all of them every frame, so only one that stops for long gets there.
const WRITTEN_LOG_LENGTH: usize = 8192;

/// Chunks that changed, in order, each entry numbered from the start of the
/// log: what lets the client's meshes look at what changed only. Nothing
/// clears it; each reader keeps the number it has read up to. The stream has
/// two, one of what it brought and took away and one of the game's writes, so
/// that the second can be read whole while the first is read in shares (ADR
/// 0044).
pub(crate) struct ChangeLog {
    entries: VecDeque<ChunkPos>,
    /// The number of the first of `entries`.
    first: u64,
    /// The entries kept, at most.
    length: usize,
}

impl ChangeLog {
    fn new(length: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            first: 0,
            length,
        }
    }

    fn push(&mut self, pos: ChunkPos) {
        if self.entries.len() == self.length {
            self.entries.pop_front();
            self.first += 1;
        }
        self.entries.push_back(pos);
    }

    /// Drops everything, so that every reader is behind, one that had read it
    /// all included.
    fn reset(&mut self) {
        self.first = self.end() + 1;
        self.entries.clear();
    }

    /// The number the next entry will take: a reader that is up to date passes
    /// it to [`since`](Self::since).
    pub(crate) fn end(&self) -> u64 {
        self.first + self.entries.len() as u64
    }

    /// The entries from number `from` on, oldest first, one chunk possibly
    /// more than once; `None` if some were dropped, or the log was reset.
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn since(&self, from: u64) -> Option<impl Iterator<Item = ChunkPos>> {
        let skip = usize::try_from(from.checked_sub(self.first)?).ok()?;
        // A range, so that a long log read in parts is not walked from its start.
        let entries = self.entries.range(skip.min(self.entries.len())..);
        Some(entries.copied())
    }
}

/// A plane of chunks through the centre's, as the client's map shows it.
// Only the client (feature `client`) reads it outside the tests.
#[cfg_attr(not(feature = "client"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Slice {
    /// Seen from above: the chunks of the centre's height, in x and z.
    Above,
    /// Seen from the side: the chunks of the centre's z, in x and y.
    Side,
}

impl Slice {
    /// The offset in chunks, in all three axes, of the chunk that is `[a, b]`
    /// from the centre in the plane.
    fn offset(self, [a, b]: [i32; 2]) -> [i32; 3] {
        match self {
            Self::Above => [a, 0, b],
            Self::Side => [a, b, 0],
        }
    }
}

/// What is known of one chunk of a [`Slice`], for the client's map.
// Only the client (feature `client`) reads it outside the tests.
#[cfg_attr(not(feature = "client"), allow(dead_code))]
pub(crate) struct ChunkStatus {
    pub(crate) chunk: ChunkPos,
    /// In chunks from the centre's chunk, on the slice's two axes: x then z
    /// from above, x then y from the side.
    pub(crate) offset: [i32; 2],
    pub(crate) loaded: bool,
    /// A job was submitted for it and its result not taken.
    pub(crate) generating: bool,
    /// The game wrote to it: it is loaded and edited, or the requested
    /// terrain has an edit of it saved.
    pub(crate) edited: bool,
}

/// The request in force and where the walk over its chunks is.
struct Request {
    /// Clamped, so that a repeated request compares equal.
    def: Terrain,
    /// The number of `def`: it grows when it changes, its stages' source
    /// included.
    revision: u64,
    /// The lowest revision whose blocks are of the source of `def`: what was
    /// made for an older one, of the same terrain, other code made. It says
    /// nothing of a terrain without stages, which has no source.
    floor: u64,
    /// The terrain of `def`, under which its edits are saved.
    terrain: TerrainId,
    /// The generator of `def`, shared with the jobs in flight.
    generator: Arc<Generator>,
    center: ChunkPos,
    radius: u32,
    /// The chunks within `radius + 1` of the centre's, as offsets from it,
    /// nearest first.
    offsets: Vec<[i32; 3]>,
    /// The same one chunk wider, within `radius + 2`: where a loaded chunk
    /// that does not wait to leave can be.
    kept: Vec<[i32; 3]>,
    /// The first offset the walk has yet to look at. Every chunk before it
    /// that exists is loaded and [current](Self::is_current), cannot be made
    /// ([`Streaming::unmakeable`]) or is being generated.
    cursor: usize,
}

impl Request {
    /// Whether a chunk of `terrain` made for `revision`, and written to by the
    /// game if `edited`, is what the request asks for: of its terrain, and made
    /// by the code it has now, if code of a game's had a part in it. An edited
    /// one is kept whole whatever code made the rest of it (ADR 0057).
    fn is_current(&self, terrain: TerrainId, revision: u64, edited: bool) -> bool {
        terrain == self.terrain
            && (edited || self.def.stages().is_empty() || revision >= self.floor)
    }

    /// Whether `pos` is within `radius + extra` chunks of the centre.
    fn within(&self, pos: ChunkPos, extra: u32) -> bool {
        // Two chunks are less than 2^59 apart on each axis, so the differences
        // fit, but their squares may not: the axes are compared with the
        // reach, which a request keeps small, before squaring.
        let delta = [
            pos.x() - self.center.x(),
            pos.y() - self.center.y(),
            pos.z() - self.center.z(),
        ];
        let reach = i64::from(self.radius) + i64::from(extra);
        delta.iter().all(|d| d.abs() <= reach)
            && delta.iter().map(|d| d * d).sum::<i64>() <= reach * reach
    }

    /// Whether the chunk at `pos`, loaded as `loaded`, is to be unloaded: it
    /// is beyond `radius + 2`, or stale (not [current](Self::is_current)) and
    /// beyond `radius + 1`, where nothing would replace it.
    fn leaves(&self, pos: ChunkPos, loaded: &Loaded) -> bool {
        !self.within(pos, 2) || (!loaded.is_current(self) && !self.within(pos, 1))
    }

    /// The square of a distance from the centre within which every chunk is
    /// before the cursor; `None` with the cursor at 0, where there may be none.
    fn walked(&self) -> Option<i64> {
        if self.cursor == 0 {
            return None;
        }
        Some(match self.offsets.get(self.cursor) {
            // Squared distances are integers: all below the next one's.
            Some(&offset) => i64::from(squared(offset)) - 1,
            // The walk is over, the whole ball of `radius + 1`.
            None => (i64::from(self.radius) + 1).pow(2),
        })
    }

    /// Where the walk goes on from once the centre has moved by `moved` chunks
    /// on each axis, `offsets` and `radius` being the new ones and `walked` what
    /// [`walked`](Self::walked) gave before: the first offset not known to have
    /// been within the old walk. What is within the square root of `walked` less
    /// the distance moved was within it, and still is before the cursor.
    fn resume(&self, walked: i64, moved: [i64; 3]) -> usize {
        let reach = i64::from(self.radius) + 1;
        // A smaller radius: beyond `radius + 1` chunks may be unloaded.
        first_beyond(&self.offsets, walked.min(reach * reach), moved)
    }
}

/// How far, in chunks on each axis, `to` is from `from`.
fn moved_between(from: ChunkPos, to: ChunkPos) -> [i64; 3] {
    // Both are chunks, within 2^58 of the origin: cannot overflow.
    [to.x() - from.x(), to.y() - from.y(), to.z() - from.z()]
}

/// The index in `offsets`, which are sorted by distance, of the first one
/// farther than the square root of `walked` less the distance of `moved`.
///
/// So the chunks at the offsets before it, around a centre that then moved by
/// `moved` chunks on each axis, are within the square root of `walked` of the
/// new one, and those at the offsets from it on, around the old centre, are all
/// that may be farther than that from the old one less the distance moved.
/// `walked` is small and not negative: the square of a distance a request
/// reaches.
fn first_beyond(offsets: &[[i32; 3]], walked: i64, moved: [i64; 3]) -> usize {
    // An axis moved more than `walked` is beyond its square root too. This
    // keeps the squares small: a jump may be of 2^59 chunks.
    if moved.iter().any(|d| d.abs() > walked) {
        return 0;
    }
    let step: i64 = moved.iter().map(|d| d * d).sum();
    // `sqrt(offset) + sqrt(step) <= sqrt(walked)`, squared twice so that it is
    // exact in integers.
    offsets.partition_point(|&offset| {
        let offset = i64::from(squared(offset));
        let rest = walked - offset - step;
        rest >= 0 && 4 * offset * step <= rest * rest
    })
}

/// A chunk that is loaded: what the world holds there, air included.
struct Loaded {
    /// The revision it was generated for.
    revision: u64,
    /// The terrain it shows, under which what the game writes to it is saved.
    terrain: TerrainId,
    /// Whether the game has written to it, now or in an earlier load.
    edited: bool,
    /// The world's version once this chunk was stored, a saved edit included: a
    /// later version of it was written by the game (ADR 0023).
    arrived: u64,
}

impl Loaded {
    /// [`Request::is_current`].
    fn is_current(&self, request: &Request) -> bool {
        request.is_current(self.terrain, self.revision, self.edited)
    }
}

/// The orders a chunk that is not loaded is owed in one terrain, and what
/// its job needs, kept here since the request may change.
struct Owed {
    def: Terrain,
    revision: u64,
    generator: Arc<Generator>,
    /// Oldest first. An order is shared by all the chunks it is owed to.
    orders: Vec<Arc<Fill>>,
}

/// What a stream is generating now, for the debug panel's map of the biomes.
// Only the client (feature `client`) reads it outside the tests.
#[cfg_attr(not(feature = "client"), allow(dead_code))]
pub(crate) struct TerrainInView<'a> {
    /// The definition of the request, clamped.
    pub(crate) def: &'a Terrain,
    /// Its generator.
    pub(crate) generator: &'a Arc<Generator>,
    /// The chunk the request is centred on.
    pub(crate) center: ChunkPos,
    /// The view distance, in chunks.
    pub(crate) radius: u32,
}

/// The job that generates one chunk, portable (ADR 0043). A saved edit is
/// decoded by a closure instead, since that needs the names of the blocks.
struct GenerateChunk {
    /// One that [travels](Terrain::travels), or the job is not sent
    /// ([`submit_chunk`]). On the page it holds what its bytes name by number.
    def: Terrain,
    pos: ChunkPos,
    /// The generator of `def`. The jobs of one request share it; a decoded
    /// job shares the one of an earlier job, if one of the last had the same
    /// definition ([`decoded_generator`]).
    generator: Arc<Generator>,
}

thread_local! {
    /// The definitions of the jobs decoded last, each with its generator, the one
    /// used last at the end: at most [`DECODED`].
    static LAST_DECODED: RefCell<Vec<(Terrain, Arc<Generator>)>> =
        const { RefCell::new(Vec::new()) };
}

/// The generators a thread keeps for the jobs it decodes (the plan of M23b). Two,
/// since the jobs of two terrains alternate when an edit or an order is owed to
/// one that is no longer in view: with one, each would throw away what the other
/// has just worked out, the regions of maps included, which take milliseconds
/// (ADR 0059).
const DECODED: usize = 2;

/// The generator of `def` for a decoded job: that of an earlier job on this
/// thread if one of the last [`DECODED`] definitions is the same, else a new one,
/// which replaces that of the definition used longest ago.
///
/// The jobs of the biomes' map use it too, so that a worker builds no noise
/// again for each.
///
/// Only a Web Worker, which has one thread, decodes jobs (tests aside). A
/// generator of its own for each job would keep no column heights
/// ([`Generator::new`]), so the chunks of a column would compute its noise
/// again each. The code of a game that a reload replaced also stays with its last
/// terrain, until another one takes its place.
pub(crate) fn decoded_generator(def: &Terrain) -> Arc<Generator> {
    LAST_DECODED.with_borrow_mut(|last| {
        let held = last.iter().position(|(held, _)| held == def);
        let entry = if let Some(index) = held {
            last.remove(index)
        } else {
            if last.len() == DECODED {
                last.remove(0);
            }
            (def.clone(), Arc::new(def.generator()))
        };
        let generator = Arc::clone(&entry.1);
        last.push(entry);
        generator
    })
}

/// The first byte of the output of a [`GenerateChunk`]: the blocks follow, or
/// why there are none.
const MADE: u8 = 0;
const FAILED: u8 = 1;

impl PortableJob for GenerateChunk {
    type Output = Result<ChunkBlocks, StageError>;

    fn run(&self) -> Self::Output {
        stages::drop_unused_copies();
        let mut blocks = ChunkBlocks::new();
        self.generator.generate(self.pos, &mut blocks)?;
        Ok(blocks)
    }

    fn encode(&self, out: &mut Vec<u8>) {
        self.def.encode(out);
        for coordinate in [self.pos.x(), self.pos.y(), self.pos.z()] {
            out.extend_from_slice(&coordinate.to_le_bytes());
        }
    }

    fn decode(mut bytes: &[u8]) -> Self {
        let def = Terrain::decode(&mut bytes);
        let [x, y, z] = std::array::from_fn(|_| {
            let (&coordinate, rest) = bytes
                .split_first_chunk()
                .expect("bytes that `encode` wrote");
            bytes = rest;
            i64::from_le_bytes(coordinate)
        });
        let generator = decoded_generator(&def);
        Self {
            def,
            pos: ChunkPos::new(x, y, z).expect("the position of a chunk"),
            generator,
        }
    }

    fn encode_output(made: &Self::Output, out: &mut Vec<u8>) {
        match made {
            Ok(blocks) => {
                out.push(MADE);
                blocks.encode(out);
            }
            Err(StageError { stage, why }) => {
                out.push(FAILED);
                // A name has no zero byte, so the first one ends it.
                out.extend_from_slice(stage.as_bytes());
                out.push(0);
                out.extend_from_slice(why.as_bytes());
            }
        }
    }

    fn decode_output(bytes: &[u8]) -> Self::Output {
        const WRITTEN: &str = "bytes that `encode_output` wrote";
        let (&tag, mut rest) = bytes.split_first().expect(WRITTEN);
        if tag == MADE {
            return Ok(ChunkBlocks::decode(&mut rest));
        }
        let text = std::str::from_utf8(rest).expect(WRITTEN);
        let (stage, why) = text.split_once('\0').expect(WRITTEN);
        Err(StageError {
            stage: stage.to_owned(),
            why: why.to_owned(),
        })
    }
}

/// The blocks of one chunk, as a job made them.
struct Made {
    pos: ChunkPos,
    revision: u64,
    terrain: TerrainId,
    /// As [`Generated::source`].
    source: Option<u64>,
    /// As [`Generated::edited`].
    edited: bool,
    blocks: ChunkBlocks,
}

/// What a job gives: the blocks of one chunk, or why there are none.
struct Generated {
    pos: ChunkPos,
    revision: u64,
    terrain: TerrainId,
    /// The source of the stages it was submitted with ([`Terrain::source`]).
    source: Option<u64>,
    /// Whether `blocks` is a saved edit, decoded, rather than the generator's.
    edited: bool,
    /// Or why a stage of the game's could not make them.
    blocks: Result<ChunkBlocks, StageError>,
}

/// Submits the job that makes the chunk at `pos` of `terrain`: decoding its
/// edit in `save` if there is one, generating it otherwise.
#[expect(clippy::too_many_arguments, reason = "the fields of a job, by parts")]
fn submit_chunk(
    group: &mut JobGroup<Generated>,
    registry: &Arc<BlockRegistry>,
    save: &Save,
    pos: ChunkPos,
    terrain: TerrainId,
    revision: u64,
    def: Terrain,
    generator: &Arc<Generator>,
) {
    let source = def.source();
    // What the job's blocks become, whichever job makes them.
    let generated = move |edited, blocks| Generated {
        pos,
        revision,
        terrain,
        source,
        edited,
        blocks,
    };
    // Not stale by the time it arrives: see `Streaming::store`.
    if let Some(edit) = save.chunk(terrain, pos) {
        let registry = Arc::clone(registry);
        group.submit(move || {
            stages::drop_unused_copies();
            generated(true, Ok(edit.decode(&registry)))
        });
    } else {
        // The stages of a linked game are values of this copy of the program: on
        // the web such a job stays on the page's thread.
        let travels = def.travels();
        let job = GenerateChunk {
            def,
            pos,
            generator: Arc::clone(generator),
        };
        if travels {
            group.submit_portable(job, move |blocks| generated(false, blocks));
        } else {
            group.submit(move || generated(false, job.run()));
        }
    }
}

/// What a save calls the terrain of `def`, which must be clamped and hold only
/// blocks of `registry` (ADR 0031). The names of the settings are part of the
/// format: `terrain.*` for the hills, and `biomes.*` with a `biome.<name>.*`
/// group each for a world of biomes, and, only where there are trees,
/// `biomes.trees` with a `tree.<name>.*` group each, and, only where there is a
/// sea, the `biomes.sea.*` group. [`Land::Empty`] has none. A `stage.<name>.*`
/// group follows for each stage of the game's (ADR 0057). The name of a biome, a
/// tree, a stage or a value has no `.`, so no two settings can be one.
///
/// Each group is at most 88 settings for a tree, 14 for a biome and 19 for a
/// stage, so 256 of each of the first two, 32 stages, the three of the layout
/// and the nine of the sea are 26 732, below the 65 535 that a record holds.
pub(crate) fn terrain_record(def: &Terrain, registry: &BlockRegistry) -> TerrainRecord {
    // The save compares bits, and the game's `-0.0` is the same terrain as its
    // `0.0`: adding `0.0` turns the first into the second.
    let number = |value: f32| Setting::F32(value + 0.0);
    let block = |id: BlockId| {
        let name = registry
            .name(id)
            .expect("the request's blocks were checked against this registry");
        Setting::Block(name.to_owned())
    };
    // The nine settings of a land, under `prefix`.
    let land = |prefix: &str, def: &TerrainDef, settings: &mut Vec<(String, Setting)>| {
        // Taken apart whole, so that a new setting does not compile until it
        // has a name here (and old records a value: see `Save::terrain`).
        let TerrainDef {
            base_height,
            amplitude,
            wavelength,
            octaves,
            roughness,
            soil_depth,
            surface,
            soil,
            rock,
        } = *def;
        let whole = |value: u8| Setting::U32(value.into());
        let named = [
            ("amplitude", number(amplitude)),
            ("base_height", number(base_height)),
            ("octaves", whole(octaves)),
            ("rock", block(rock)),
            ("roughness", number(roughness)),
            ("soil", block(soil)),
            ("soil_depth", whole(soil_depth)),
            ("surface", block(surface)),
            ("wavelength", number(wavelength)),
        ];
        settings.extend(
            named
                .into_iter()
                .map(|(name, value)| (format!("{prefix}{name}"), value)),
        );
    };
    let mut settings = Vec::new();
    match &def.world.land {
        Land::Hills(terrain) => land("terrain.", terrain, &mut settings),
        Land::Biomes {
            layout,
            biomes,
            trees,
        } => {
            let BiomeLayout {
                size,
                blend,
                trees: factor,
                sea,
            } = *layout;
            settings.push(("biomes.blend".to_owned(), number(blend)));
            settings.push(("biomes.size".to_owned(), number(size)));
            if let Some(sea) = sea {
                sea_settings(sea, registry, &mut settings);
            }
            for biome in biomes.as_slice() {
                let prefix = format!("biome.{}.", biome.name);
                let named = |name: &str, value| (format!("{prefix}{name}"), value);
                settings.push(named("humidity", number(biome.humidity)));
                settings.push(named("temperature", number(biome.temperature)));
                land(&prefix, &biome.land, &mut settings);
                if let Some(HighGround {
                    from,
                    surface,
                    soil,
                }) = biome.high
                {
                    settings.push(named("high.from", number(from)));
                    settings.push(named("high.soil", block(soil)));
                    settings.push(named("high.surface", block(surface)));
                }
            }
            if !trees.as_slice().is_empty() {
                settings.push(("biomes.trees".to_owned(), number(factor)));
                tree_settings(trees, registry, &mut settings);
            }
        }
        // No settings at all, which no other land has.
        Land::Empty => {}
    }
    stage_settings(def.stages(), &mut settings);
    TerrainRecord {
        generator: GENERATOR_VERSION,
        seed: def.world.seed,
        settings,
    }
}

/// The settings of each of `stages` in a [`terrain_record`], under
/// `stage.<name>.`. The id is left out: it depends on the order of declaration.
fn stage_settings(stages: &[ListedStage], settings: &mut Vec<(String, Setting)>) {
    // At most 32.
    for (order, stage) in (0..).zip(stages) {
        let mut push = |setting: &str, value| {
            settings.push((format!("stage.{}.{setting}", stage.name), value));
        };
        push("version", Setting::U32(stage.version));
        push("order", Setting::U32(order));
        let place = match stage.place {
            Place::BeforeTrees => 0,
            Place::AfterTrees => 1,
        };
        push("place", Setting::U32(place));
        for (name, value) in &stage.values {
            // A clamped terrain has no `-0.0`.
            push(&format!("value.{name}"), Setting::F32(*value));
        }
    }
}

/// The settings of `sea` in a [`terrain_record`], under `biomes.sea.`.
fn sea_settings(sea: Sea, registry: &BlockRegistry, settings: &mut Vec<(String, Setting)>) {
    // Taken apart whole, so that a new setting does not compile until it has a
    // name here.
    let Sea {
        level,
        share,
        size,
        coast,
        depth,
        beach_height,
        water,
        floor,
        beach,
    } = sea;
    // Adding `0.0` turns a `-0.0` into `0.0`, as for the other numbers.
    let number = |value: f32| Setting::F32(value + 0.0);
    let block = |id: BlockId| {
        let name = registry
            .name(id)
            .expect("the request's blocks were checked against this registry");
        Setting::Block(name.to_owned())
    };
    let named = [
        ("beach", block(beach)),
        ("beach_height", Setting::U32(beach_height.into())),
        ("coast", number(coast)),
        ("depth", number(depth)),
        ("floor", block(floor)),
        ("level", number(level)),
        ("share", number(share)),
        ("size", number(size)),
        ("water", block(water)),
    ];
    settings.extend(
        named
            .into_iter()
            .map(|(name, value)| (format!("biomes.sea.{name}"), value)),
    );
}

/// The settings of each of `trees` in a [`terrain_record`], under
/// `tree.<name>.`.
fn tree_settings(trees: &Trees, registry: &BlockRegistry, settings: &mut Vec<(String, Setting)>) {
    let name_of = |id: BlockId| {
        registry
            .name(id)
            .expect("the request's blocks were checked against this registry")
    };
    for tree in trees.as_slice() {
        // Taken apart whole, so that a new setting does not compile until it
        // has a name here.
        let Tree {
            name,
            trunk,
            height: [lowest, highest],
            crown,
            spacing,
            on,
            grows,
        } = tree;
        let mut push = |setting: &str, value| {
            settings.push((format!("tree.{name}.{setting}"), value));
        };
        let block = |id: BlockId| Setting::Block(name_of(id).to_owned());
        let whole = |value: u8| Setting::U32(value.into());
        push("trunk", block(*trunk));
        push("height.min", whole(*lowest));
        push("height.max", whole(*highest));
        push("spacing", whole(*spacing));
        // By name, since ids change between runs.
        let mut on: Vec<&str> = on.iter().map(|&id| name_of(id)).collect();
        on.sort_unstable();
        for (n, surface) in on.into_iter().enumerate() {
            push(&format!("on.{n}"), Setting::Block(surface.to_owned()));
        }
        for (biome, density) in grows {
            // Adding `0.0` turns a `-0.0` into `0.0`, as for the other numbers.
            push(&format!("grows.{biome}"), Setting::F32(density + 0.0));
        }
        if let Some(Crown { leaves, shape }) = *crown {
            push("crown.leaves", block(leaves));
            // 0 for a ball and 1 for a cone.
            match shape {
                CrownShape::Ball { radius } => {
                    push("crown.shape", Setting::U32(0));
                    push("crown.radius", whole(radius));
                }
                CrownShape::Cone { radius, height } => {
                    push("crown.shape", Setting::U32(1));
                    push("crown.radius", whole(radius));
                    push("crown.height", whole(height));
                }
            }
        }
    }
}

/// The chunk at `offset` from `center`, or `None` past the edge of the world,
/// where there are no chunks.
fn offset_from(center: ChunkPos, offset: [i32; 3]) -> Option<ChunkPos> {
    let [x, y, z] = offset.map(i64::from);
    // Cannot overflow: a chunk's coordinates are within 2^58.
    ChunkPos::new(center.x() + x, center.y() + y, center.z() + z)
}

/// The square of the length of an offset of [`offsets`].
fn squared([x, y, z]: [i32; 3]) -> i32 {
    x * x + y * y + z * z
}

/// The offsets of the chunks within `radius + 1` of a centre, by distance, x, y
/// and z. `radius` is at most one more than [`MAX_STREAM_RADIUS`].
fn offsets(radius: u32) -> Vec<[i32; 3]> {
    let reach = radius as i32 + 1;
    let mut offsets: Vec<[i32; 3]> = (-reach..=reach)
        .flat_map(|x| (-reach..=reach).flat_map(move |y| (-reach..=reach).map(move |z| [x, y, z])))
        .filter(|&offset| squared(offset) <= reach * reach)
        .collect();
    offsets.sort_unstable_by_key(|&offset| (squared(offset), offset));
    offsets
}

/// The stream of one world. A world that never asked for one has no request
/// and is loaded everywhere.
///
/// The methods that change blocks take the [`hive_world::World`] the chunks go
/// into and the [`Save`] its edits are kept in, which must be the same every
/// time.
pub(crate) struct Streaming {
    group: JobGroup<Generated>,
    request: Option<Request>,
    loaded: BTreeMap<ChunkPos, Loaded>,
    /// The chunks the game wrote to whose edit is not yet in the `Save`:
    /// loaded, or any chunk of a world without a request.
    unsaved: BTreeSet<ChunkPos>,
    /// The world's registry, for the jobs that decode: cloned once each time the
    /// world's changes, at a reload.
    registry: Arc<BlockRegistry>,
    /// The chunks with a job whose result has not been taken: at most one job
    /// each.
    generating: BTreeSet<ChunkPos>,
    /// The chunks of `generating` whose job was submitted because they are
    /// owed: at most [`MAX_OWED_GENERATING`].
    owed_generating: BTreeSet<ChunkPos>,
    /// The chunks that are owed orders, by the terrain they are owed in.
    owed: BTreeMap<(TerrainId, ChunkPos), Owed>,
    /// The loaded chunks that wait to leave, the first queued first. After
    /// [`update`](Self::update), every loaded chunk that
    /// [`leaves`](Request::leaves) is here; one may be here that no longer
    /// does, and is dropped when its turn comes. A chunk leaves `loaded` only
    /// from here, so each entry is a loaded chunk.
    leaving: VecDeque<ChunkPos>,
    /// The chunks of `leaving`, so that none is in it twice.
    queued: BTreeSet<ChunkPos>,
    /// The centre, the radius and the revision that `leaving` was last
    /// collected for.
    collected: Option<(ChunkPos, u32, u64)>,
    /// The chunks that entered or left `loaded` or were stored again.
    streamed: ChangeLog,
    /// The chunks the game wrote to, one entry a chunk for a batch.
    written: ChangeLog,
    /// The last revision given, of any definition.
    revision: u64,
    /// The first revision since the stages were last set: the floor of a request
    /// for another definition, whose older chunks another source may have made.
    first_revision: u64,
    /// The source of the running game's stages; `None` if it declared none.
    source: Option<u64>,
    /// The first error of a stage of the running game's. While there is one,
    /// nothing is submitted.
    stage_error: Option<StageError>,
    /// The older sources that failed on a chunk, each logged once.
    failed_sources: BTreeSet<u64>,
    /// The chunks the request cannot have, since a stage of the older source it
    /// still has fails on them: not wanted again until it changes.
    unmakeable: BTreeSet<ChunkPos>,
    /// The chunks generated or decoded since the world was made, stored or
    /// not.
    chunks: u64,
    /// The time the jobs of those chunks took.
    job_time: Duration,
}

impl Streaming {
    /// A stream of jobs of `jobs` for a world of the blocks in `registry`.
    pub(crate) fn new(jobs: &Jobs, registry: Arc<BlockRegistry>) -> Self {
        Self {
            group: jobs.group(),
            request: None,
            loaded: BTreeMap::new(),
            unsaved: BTreeSet::new(),
            registry,
            generating: BTreeSet::new(),
            owed_generating: BTreeSet::new(),
            owed: BTreeMap::new(),
            leaving: VecDeque::new(),
            queued: BTreeSet::new(),
            collected: None,
            streamed: ChangeLog::new(STREAMED_LOG_LENGTH),
            written: ChangeLog::new(WRITTEN_LOG_LENGTH),
            revision: 0,
            first_revision: 0,
            source: None,
            stage_error: None,
            failed_sources: BTreeSet::new(),
            unmakeable: BTreeSet::new(),
            chunks: 0,
            job_time: Duration::ZERO,
        }
    }

    /// Gives the jobs submitted from here on the new registry of the world,
    /// which has every block of the old one under the same ids (ADR 0036), so
    /// the results of the jobs in flight still fit.
    pub(crate) fn set_registry(&mut self, registry: Arc<BlockRegistry>) {
        self.registry = registry;
    }

    /// Takes the stages of the game that runs from here on, `None` if it
    /// declared none, as it starts and at a reload (ADR 0057), and forgets the
    /// error of the one before.
    ///
    /// What these declare as the old ones did goes over to them: the request,
    /// whose chunks are then all made again but the edited ones, and the orders
    /// owed in any terrain. The rest keeps the old source and what it made.
    pub(crate) fn set_stages(&mut self, stages: Option<&WorldStages>) {
        self.source = stages.map(WorldStages::source);
        self.stage_error = None;
        self.revision += 1;
        self.first_revision = self.revision;
        let Some(stages) = stages else {
            return;
        };
        // One generator a terrain, for the request and all its owed chunks: two
        // definitions of one terrain have the same stages.
        let mut moved: BTreeMap<TerrainId, Option<(Terrain, Arc<Generator>)>> = BTreeMap::new();
        let move_over = |def: &Terrain| {
            let def = def.moved_to(stages)?;
            let generator = Arc::new(def.generator());
            Some((def, generator))
        };
        if let Some(request) = &mut self.request {
            let over = move_over(&request.def);
            if let Some((def, generator)) = &over {
                request.def = def.clone();
                request.generator = Arc::clone(generator);
                request.revision = self.revision;
                request.floor = self.revision;
                request.cursor = 0;
                self.unmakeable.clear();
            }
            moved.insert(request.terrain, over);
        }
        for (&(terrain, _), owed) in &mut self.owed {
            let over = moved.entry(terrain).or_insert_with(|| move_over(&owed.def));
            if let Some((def, generator)) = over {
                owed.def = def.clone();
                owed.generator = Arc::clone(generator);
                owed.revision = self.revision;
            }
        }
    }

    /// Why a stage of the running game's could not make a chunk: the first error
    /// of any, after which no job is submitted, so that the game is paused before
    /// the next. That chunk is still wanted, or owed its orders.
    pub(crate) fn stage_error(&self) -> Option<&StageError> {
        self.stage_error.as_ref()
    }

    /// Makes `def` over `area` the request. It only records it: the work is
    /// [`update`](Self::update)'s. The first request removes every chunk of
    /// `world` and forgets which were unsaved; `save` keeps what it has. The
    /// blocks of `def` are of `world`'s registry, which the caller's conversion
    /// from the Game API's ids gives.
    ///
    /// # Errors
    ///
    /// See [`StreamError`]; the request in force stays.
    pub(crate) fn request(
        &mut self,
        world: &mut hive_world::World,
        save: &mut Save,
        def: Terrain,
        area: &StreamArea,
    ) -> Result<(), StreamError> {
        let def = def.clamped();
        if area.radius > MAX_STREAM_RADIUS {
            return Err(StreamError::RadiusTooLarge);
        }
        let center = convert::engine_pos(area.center).chunk();

        let Some(request) = &mut self.request else {
            let written: Vec<ChunkPos> = world.chunks().map(|(pos, _)| pos).collect();
            for pos in written {
                world.remove_chunk(pos);
            }
            self.unsaved.clear();
            self.revision += 1;
            self.request = Some(Request {
                terrain: save.terrain(terrain_record(&def, world.registry())),
                generator: Arc::new(def.generator()),
                def,
                revision: self.revision,
                floor: self.first_revision,
                center,
                radius: area.radius,
                offsets: offsets(area.radius),
                kept: offsets(area.radius + 1),
                cursor: 0,
            });
            // The world was just emptied, with no entry to say so.
            self.streamed.reset();
            self.written.reset();
            return Ok(());
        };
        if request.def != def {
            self.revision += 1;
            request.revision = self.revision;
            request.floor = self.first_revision;
            self.unmakeable.clear();
            request.terrain = save.terrain(terrain_record(&def, world.registry()));
            // The orders still owed to the old terrain keep its generator
            // alive: it starts over with only the columns they need.
            request.generator.forget_columns();
            request.generator = Arc::new(def.generator());
            request.def = def;
            request.cursor = 0;
        }
        if request.center != center || request.radius != area.radius {
            let walked = request.walked();
            let moved = moved_between(request.center, center);
            if request.radius != area.radius {
                request.offsets = offsets(area.radius);
                request.kept = offsets(area.radius + 1);
            }
            request.center = center;
            request.radius = area.radius;
            request.cursor = walked.map_or(0, |walked| request.resume(walked, moved));
        }
        Ok(())
    }

    /// The terrain in view, under which its edits are saved; `None` without a
    /// request.
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn terrain(&self) -> Option<TerrainId> {
        self.request.as_ref().map(|request| request.terrain)
    }

    /// Whether the chunk at `pos` is loaded: every chunk is without a request.
    pub(crate) fn is_loaded(&self, pos: ChunkPos) -> bool {
        self.request.is_none() || self.loaded.contains_key(&pos)
    }

    /// The world's version once the chunk at `pos` was stored, so that a later
    /// version of it or of its border is a write of the game's; `None` if it is
    /// not loaded. 0 without a request, where nothing arrives and every write
    /// is the game's.
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn arrived(&self, pos: ChunkPos) -> Option<u64> {
        if self.request.is_none() {
            return Some(0);
        }
        self.loaded.get(&pos).map(|loaded| loaded.arrived)
    }

    /// The chunk the request is centred on; `None` without a request.
    // Only the client (feature `client`) reads these outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn center(&self) -> Option<ChunkPos> {
        self.request.as_ref().map(|request| request.center)
    }

    /// What the request generates and where; `None` without a request.
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn terrain_in_view(&self) -> Option<TerrainInView<'_>> {
        self.request.as_ref().map(|request| TerrainInView {
            def: &request.def,
            generator: &request.generator,
            center: request.center,
            radius: request.radius,
        })
    }

    /// The chunks that arrived or left, the newest last. Empty without a
    /// request; the first one resets it.
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn streamed_log(&self) -> &ChangeLog {
        &self.streamed
    }

    /// The chunks the game wrote to, the newest last, as
    /// [`streamed_log`](Self::streamed_log).
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn written_log(&self) -> &ChangeLog {
        &self.written
    }

    /// The chunks with a job whose result has not been taken.
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn generating(&self) -> usize {
        self.generating.len()
    }

    /// How far, in chunks, a slice of [`slice_statuses`](Self::slice_statuses)
    /// reaches, which is `radius + 2`, and the status of each of its chunks
    /// inside the world: those of `slice` within that distance of the centre's.
    /// `None` without a request.
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn slice_statuses(
        &self,
        save: &Save,
        slice: Slice,
    ) -> Option<(u32, Vec<ChunkStatus>)> {
        let request = self.request.as_ref()?;
        let reach = request.radius as i32 + 2;
        let statuses = (-reach..=reach)
            .flat_map(|a| (-reach..=reach).map(move |b| [a, b]))
            .filter(|&[a, b]| a * a + b * b <= reach * reach)
            .filter_map(|offset| {
                let pos = offset_from(request.center, slice.offset(offset))?;
                let loaded = self.loaded.get(&pos);
                Some(ChunkStatus {
                    chunk: pos,
                    offset,
                    loaded: loaded.is_some(),
                    generating: self.generating.contains(&pos),
                    edited: loaded.is_some_and(|loaded| loaded.edited)
                        || save.chunk(request.terrain, pos).is_some(),
                })
            })
            .collect();
        Some((request.radius + 2, statuses))
    }

    /// Records that the game wrote to the chunk at `pos`, which is loaded:
    /// once for a batch, however many of its blocks are in the chunk. The chunk
    /// is then unsaved, with or without a request.
    pub(crate) fn mark_edited(&mut self, pos: ChunkPos) {
        if self.request.is_none() {
            self.unsaved.insert(pos);
        } else if let Some(loaded) = self.loaded.get_mut(&pos) {
            loaded.edited = true;
            self.unsaved.insert(pos);
            self.written.push(pos);
        }
    }

    /// Encodes the chunk at `pos` of `world` into `save`, under `terrain`, if
    /// it is unsaved. No chunk there is an edit of air.
    fn keep(
        &mut self,
        world: &hive_world::World,
        save: &mut Save,
        pos: ChunkPos,
        terrain: TerrainId,
    ) {
        if self.unsaved.remove(&pos) {
            let chunk = world.chunk(pos).map(Chunk::content);
            save.set_chunk(terrain, pos, chunk, world.registry());
        }
    }

    /// Encodes every unsaved chunk of `world` into `save`, each under the
    /// terrain it was loaded with, or [`TerrainId::WRITTEN`] without a request.
    pub(crate) fn keep_all(&mut self, world: &hive_world::World, save: &mut Save) {
        for pos in std::mem::take(&mut self.unsaved) {
            let terrain = if self.request.is_none() {
                TerrainId::WRITTEN
            } else {
                self.loaded
                    .get(&pos)
                    .expect("an unsaved chunk is loaded: it is saved as it leaves")
                    .terrain
            };
            let chunk = world.chunk(pos).map(Chunk::content);
            save.set_chunk(terrain, pos, chunk, world.registry());
        }
    }

    /// Leaves each of `chunks`, which are not loaded, owed `fill` in the
    /// requested terrain, after what it is already owed there. Without a
    /// request every chunk is loaded, so there is none to give.
    pub(crate) fn owe(&mut self, fill: &Arc<Fill>, chunks: &[ChunkPos]) {
        let Some(request) = &self.request else {
            debug_assert!(chunks.is_empty(), "every chunk is loaded");
            return;
        };
        for &pos in chunks {
            debug_assert!(
                self.loaded
                    .get(&pos)
                    .is_none_or(|loaded| loaded.terrain != request.terrain),
                "a loaded chunk is written, not owed"
            );
            let owed = self
                .owed
                .entry((request.terrain, pos))
                .or_insert_with(|| Owed {
                    def: request.def.clone(),
                    revision: request.revision,
                    generator: Arc::clone(&request.generator),
                    orders: Vec::new(),
                });
            // The same terrain, maybe asked for again since.
            owed.def = request.def.clone();
            owed.revision = request.revision;
            owed.generator = Arc::clone(&request.generator);
            owed.orders.push(Arc::clone(fill));
        }
    }

    /// Takes the chunks that are ready into `world`, until it has stored
    /// [`MIXED_CHUNKS_PER_TICK`] that are not of a single block, an owed one
    /// counting as [`OWED_COST`] of them. Nothing else limits it, but at most
    /// [`MAX_GENERATING`] results can be waiting.
    pub(crate) fn receive(&mut self, world: &mut hive_world::World, save: &mut Save) {
        let mut taken = 0;
        while taken < MIXED_CHUNKS_PER_TICK {
            let Some(finished) = self.group.try_next() else {
                break;
            };
            taken += self.accept(world, save, finished);
        }
    }

    /// Unloads a share of the chunks that are too far from the centre
    /// ([`LEAVING_PER_TICK`] or, if more, one in [`LEAVING_SHARE`] of those
    /// that wait) and submits jobs for owed chunks and then for the nearest
    /// wanted ones, up to [`MAX_GENERATING`] in flight.
    pub(crate) fn update(&mut self, world: &mut hive_world::World, save: &mut Save) {
        self.collect();
        let share = LEAVING_PER_TICK.max(self.leaving.len() / LEAVING_SHARE);
        self.unload(world, save, share);
        self.submit(save);
    }

    /// Submits and takes until no chunk is wanted, owed or being generated,
    /// waiting for the jobs, and unloads all that is too far, with no share. A
    /// stage that fails ends it.
    pub(crate) fn finish(&mut self, world: &mut hive_world::World, save: &mut Save) {
        while self.stage_error.is_none() {
            self.collect();
            self.unload(world, save, usize::MAX);
            self.submit(save);
            let Some(finished) = self.group.wait_next() else {
                break;
            };
            self.accept(world, save, finished);
        }
    }

    /// Submits and takes until no chunk is owed an order, waiting for the
    /// jobs, with no share of a tick. Other results that come first are taken
    /// as in any tick; nothing else is submitted or unloaded. A stage that fails
    /// ends it, with what is still owed.
    pub(crate) fn finish_orders(&mut self, world: &mut hive_world::World, save: &mut Save) {
        while self.stage_error.is_none() && !self.owed.is_empty() {
            self.submit_owed(save);
            let finished = self
                .group
                .wait_next()
                .expect("an owed chunk has a job, or waits for one of its position");
            self.accept(world, save, finished);
        }
    }

    /// The loaded chunks that wait to leave and the chunks that are owed an
    /// order.
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn waiting(&self) -> usize {
        self.leaving.len() + self.owed.len()
    }

    /// The chunks generated or decoded since the world was made, whether or not
    /// they were stored or changed it.
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn chunks_generated(&self) -> u64 {
        self.chunks
    }

    /// The time the jobs of the results taken so far took.
    // Only the client (feature `client`) reads it outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) fn job_time(&self) -> Duration {
        self.job_time
    }

    /// Whether the chunk at `pos` is to be generated: near enough, not loaded
    /// with what the request [asks for](Request::is_current), and not one that
    /// cannot be made.
    fn wanted(&self, pos: ChunkPos) -> bool {
        self.request.as_ref().is_some_and(|request| {
            request.within(pos, 1)
                && self
                    .loaded
                    .get(&pos)
                    .is_none_or(|loaded| !loaded.is_current(request))
                && !self.unmakeable.contains(&pos)
        })
    }

    /// Takes one result, and says what it counts towards the
    /// [`MIXED_CHUNKS_PER_TICK`] of a tick.
    fn accept(
        &mut self,
        world: &mut hive_world::World,
        save: &mut Save,
        finished: Finished<Generated>,
    ) -> usize {
        let Generated {
            pos,
            revision,
            terrain,
            source,
            edited,
            blocks,
        } = finished.value;
        let submitted = self.generating.remove(&pos);
        debug_assert!(submitted, "one job a chunk");
        self.owed_generating.remove(&pos);
        let cost = match blocks {
            Ok(blocks) => {
                self.job_time += finished.time;
                self.chunks += 1;
                let made = Made {
                    pos,
                    revision,
                    terrain,
                    source,
                    edited,
                    blocks,
                };
                self.take(world, save, made)
            }
            // Nothing of it is stored.
            Err(error) => {
                self.fail(pos, terrain, source, error);
                0
            }
        };
        // Still wanted (made for an old definition or by old code): the walk
        // may have passed it, so it starts over.
        if self.wanted(pos)
            && let Some(request) = &mut self.request
        {
            request.cursor = 0;
        }
        cost
    }

    /// Takes the `error` of a stage of `source` on the chunk at `pos` of
    /// `terrain`.
    ///
    /// One of the running game's is kept for the simulation to pause the game,
    /// and the chunk's orders stay owed. One of an older source pauses nothing.
    /// If what asked for the chunk went over to the running game's stages, it is
    /// submitted again with those; if it did not, no code can make the chunk, so
    /// the request goes without it and its orders are dropped.
    fn fail(&mut self, pos: ChunkPos, terrain: TerrainId, source: Option<u64>, error: StageError) {
        if source == self.source {
            self.stage_error.get_or_insert(error);
            return;
        }
        if source.is_some_and(|source| self.failed_sources.insert(source)) {
            #[cfg(feature = "client")]
            log::warn!("a module that was replaced could not make a chunk: {error}");
        }
        let same_source = |def: &Terrain| def.source() == source;
        if self
            .request
            .as_ref()
            .is_some_and(|request| request.terrain == terrain && same_source(&request.def))
        {
            self.unmakeable.insert(pos);
        }
        if let Entry::Occupied(owed) = self.owed.entry((terrain, pos))
            && same_source(&owed.get().def)
        {
            let dropped = owed.remove().orders.len();
            #[cfg(feature = "client")]
            log::warn!(
                "{dropped} orders to fill blocks of the chunk at ({}, {}, {}) are lost: \
                 only the module that was replaced could make it",
                pos.x(),
                pos.y(),
                pos.z()
            );
            #[cfg(not(feature = "client"))]
            let _ = dropped;
        }
    }

    /// Takes the blocks of one chunk, with the orders it was owed, and says what
    /// that counts, as [`accept`](Self::accept).
    fn take(&mut self, world: &mut hive_world::World, save: &mut Save, made: Made) -> usize {
        let pos = made.pos;
        if let Entry::Occupied(owed) = self.owed.entry((made.terrain, pos)) {
            // Made by code that a reload replaced since: the orders are for the
            // land of the new one, which is asked for next. Not stored either,
            // since a chunk loaded with a terrain is owed nothing in it.
            if !made.edited && made.source != owed.get().def.source() {
                return 0;
            }
            let owed = owed.remove();
            self.complete(world, save, made, &owed.orders);
            return OWED_COST;
        }
        let stored = self.store(world, save, &made);
        // Air is no chunk of the world, and a chunk of one block is stored as
        // that: neither costs a tick anything to speak of.
        usize::from(stored && world.chunk(pos).is_some_and(|c| c.uniform().is_none()))
    }

    /// Writes `orders` into a result its chunk was owed them for. One they
    /// changed is an edit: it comes into the world, unsaved, if its terrain is
    /// still the one requested and it is wanted, and otherwise goes into
    /// `save` and never into the world. One they did not change is not saved,
    /// and comes into the world only if its terrain is still the one
    /// requested: its job may have been submitted after the request changed,
    /// so however old its revision, nothing of it is to be shown.
    fn complete(
        &mut self,
        world: &mut hive_world::World,
        save: &mut Save,
        mut generated: Made,
        orders: &[Arc<Fill>],
    ) {
        let pos = generated.pos;
        let mut changed = false;
        for fill in orders {
            changed |= fill.apply(pos, &mut generated.blocks);
        }
        let requested = self
            .request
            .as_ref()
            .is_some_and(|request| request.terrain == generated.terrain);
        if !changed {
            if requested {
                self.store(world, save, &generated);
            }
            return;
        }
        generated.edited = true;
        if requested && self.wanted(pos) {
            let stored = self.store(world, save, &generated);
            debug_assert!(stored, "wanted and of the requested terrain");
            // Not `mark_edited`: the version it arrived at covers the orders,
            // so that the meshes take it as any chunk that streams in.
            self.unsaved.insert(pos);
        } else {
            let blocks = Some(&generated.blocks);
            save.set_chunk(generated.terrain, pos, blocks, world.registry());
        }
    }

    /// Puts a generated chunk into `world`, if it is wanted and is what the
    /// request [asks for](Request::is_current) or newer than what is there, and
    /// says whether it did.
    /// What it replaces is saved first.
    fn store(&mut self, world: &mut hive_world::World, save: &mut Save, generated: &Made) -> bool {
        let pos = generated.pos;
        let Some(request) = &self.request else {
            return false;
        };
        let current = request.is_current(generated.terrain, generated.revision, generated.edited);
        let loaded = self.loaded.get(&pos);
        let newer = loaded.is_none_or(|loaded| loaded.revision < generated.revision);
        if !self.wanted(pos) || !(current || newer) {
            return false;
        }
        if let Some(terrain) = loaded.map(|loaded| loaded.terrain) {
            self.keep(world, save, pos, terrain);
        }
        // A saved edit cannot be older than the one just saved: a chunk is
        // written in a terrain only while loaded with it, and has one job.
        world
            .replace_chunk(pos, &generated.blocks)
            .expect("the request's and the saved blocks are of this registry");
        let loaded = Loaded {
            revision: generated.revision,
            terrain: generated.terrain,
            edited: generated.edited,
            arrived: world.version(),
        };
        self.loaded.insert(pos, loaded);
        // Stored again with equal blocks too: the version it arrived at moved.
        self.streamed.push(pos);
        true
    }

    /// Appends to `leaving` the loaded chunks that leave and are not in it, if
    /// the request is not the one last collected for. After a move alone, only
    /// the chunks the move may have put out of reach are looked at, nearest
    /// the old centre first; after a new radius or definition, every loaded
    /// one, in `ChunkPos` order.
    ///
    /// The first of those relies on `loaded` not having changed under another
    /// request than the one collected for: [`receive`](Self::receive) comes
    /// before a tick's requests and [`update`](Self::update) after them.
    fn collect(&mut self) {
        let Some(request) = &self.request else {
            return;
        };
        let current = (request.center, request.radius, request.revision);
        let last = self.collected.replace(current);
        if last == Some(current) {
            return;
        }
        let mut queue = |pos: ChunkPos, loaded: &Loaded| {
            if request.leaves(pos, loaded) && self.queued.insert(pos) {
                self.leaving.push_back(pos);
            }
        };
        match last {
            Some((center, radius, revision))
                if radius == request.radius && revision == request.revision =>
            {
                let reach = i64::from(radius) + 1;
                let moved = moved_between(center, request.center);
                let first = first_beyond(&request.kept, reach * reach, moved);
                for &offset in &request.kept[first..] {
                    // Within `radius + 1` of the new centre nothing leaves:
                    // told before any lookup, which costs more.
                    let Some(pos) = offset_from(center, offset) else {
                        continue;
                    };
                    if request.within(pos, 1) {
                        continue;
                    }
                    if let Some(loaded) = self.loaded.get(&pos) {
                        queue(pos, loaded);
                    }
                }
            }
            _ => {
                for (&pos, loaded) in &self.loaded {
                    queue(pos, loaded);
                }
            }
        }
    }

    /// Removes chunks from the front of `leaving` until `share` of them have
    /// left. One that no longer leaves (the centre came back, or it was
    /// replaced) is dropped from the queue and is none of the share. The
    /// unsaved ones are saved first.
    fn unload(&mut self, world: &mut hive_world::World, save: &mut Save, share: usize) {
        let mut left = 0;
        while left < share
            && let Some(pos) = self.leaving.pop_front()
        {
            self.queued.remove(&pos);
            let leaves = self
                .request
                .as_ref()
                .zip(self.loaded.get(&pos))
                .is_some_and(|(request, loaded)| request.leaves(pos, loaded));
            if !leaves {
                continue;
            }
            let Some(loaded) = self.loaded.remove(&pos) else {
                continue;
            };
            left += 1;
            self.streamed.push(pos);
            self.keep(world, save, pos, loaded.terrain);
            world.remove_chunk(pos);
        }
    }

    /// Submits jobs for owed chunks that have none, in the order of their
    /// terrains and positions, up to [`MAX_OWED_GENERATING`] of them in
    /// flight and [`MAX_GENERATING`] in all. One whose position has a job, of
    /// whichever terrain, waits for it. None once a stage has failed.
    fn submit_owed(&mut self, save: &Save) {
        if self.stage_error.is_some() {
            return;
        }
        for (&(terrain, pos), owed) in &self.owed {
            if self.owed_generating.len() >= MAX_OWED_GENERATING
                || self.generating.len() >= MAX_GENERATING
            {
                break;
            }
            if !self.generating.insert(pos) {
                continue;
            }
            self.owed_generating.insert(pos);
            submit_chunk(
                &mut self.group,
                &self.registry,
                save,
                pos,
                terrain,
                owed.revision,
                owed.def.clone(),
                &owed.generator,
            );
        }
    }

    /// [`submit_owed`](Self::submit_owed), then walks the offsets from the
    /// cursor and submits the wanted chunks that have no job, up to
    /// [`MAX_GENERATING`] in flight.
    fn submit(&mut self, save: &Save) {
        self.submit_owed(save);
        while self.stage_error.is_none() && self.generating.len() < MAX_GENERATING {
            let Some(request) = &mut self.request else {
                return;
            };
            let Some(&offset) = request.offsets.get(request.cursor) else {
                return;
            };
            request.cursor += 1;
            // Chunks past the edge of the world do not exist, so are never
            // wanted.
            let Some(pos) = offset_from(request.center, offset) else {
                continue;
            };
            if self.generating.contains(&pos) || !self.wanted(pos) {
                continue;
            }
            let Some(request) = &self.request else {
                return;
            };
            self.generating.insert(pos);
            submit_chunk(
                &mut self.group,
                &self.registry,
                save,
                pos,
                request.terrain,
                request.revision,
                request.def.clone(),
                &request.generator,
            );
        }
    }
}

impl fmt::Debug for Streaming {
    // Not the chunks nor the generator, whose stages are opaque.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let request = self.request.as_ref();
        f.debug_struct("Streaming")
            .field("center", &request.map(|r| r.center))
            .field("radius", &request.map(|r| r.radius))
            .field("loaded", &self.loaded.len())
            .field("unsaved", &self.unsaved.len())
            .field("generating", &self.generating.len())
            .field("leaving", &self.leaving.len())
            .field("owed", &self.owed.len())
            .field("chunks", &self.chunks)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use hive_world::{BlockProperties, CHUNK_SIZE, Chunk, RegistryBuilder};

    use super::fingerprint::{CASES, hash};

    use super::*;
    use crate::convert::{api_block, api_pos};
    use crate::stages::WorldStages;
    use crate::{
        BlockId, EditError, Frame, Game, PresentInput, Runner, Setup, SetupError, StageDef,
        StageId, StageUse, TerrainDef, TickInput, TickRate, World, WorldGenDef, WorldPos,
        WorldState,
    };
    use crate::{Fill, Over, Shape};

    /// The settings of a definition of hills, to change them.
    fn hills_of(def: &mut WorldGenDef) -> &mut TerrainDef {
        let crate::Land::Hills(terrain) = &mut def.land else {
            panic!("hills");
        };
        terrain
    }

    /// The engine's definition of the land of `def`.
    fn engine_def(registry: &BlockRegistry, def: &WorldGenDef) -> hive_worldgen::WorldGenDef {
        convert::engine_world_gen(registry, None, None, def)
            .expect("declared")
            .world
    }

    /// What a save calls the terrain of the land `def` alone.
    fn terrain_record(def: &hive_worldgen::WorldGenDef, registry: &BlockRegistry) -> TerrainRecord {
        super::terrain_record(&def.clone().into(), registry)
    }

    const SIZE: i64 = CHUNK_SIZE as i64;

    fn chunk(x: i64, y: i64, z: i64) -> ChunkPos {
        ChunkPos::new(x, y, z).expect("in range")
    }

    /// A block of the chunk `(x, y, z)`.
    fn block_of(x: i64, y: i64, z: i64) -> WorldPos {
        WorldPos::new(x * SIZE + 1, y * SIZE + 2, z * SIZE + 3)
    }

    /// An area around the chunk `(x, y, z)`.
    fn around(x: i64, y: i64, z: i64, radius: u32) -> StreamArea {
        StreamArea {
            center: block_of(x, y, z),
            radius,
        }
    }

    /// The chunks within `reach` of `center`, in `ChunkPos` order.
    fn ball(center: [i64; 3], reach: i64) -> Vec<ChunkPos> {
        let [cx, cy, cz] = center;
        let mut chunks = Vec::new();
        for x in -reach..=reach {
            for y in -reach..=reach {
                for z in -reach..=reach {
                    if x * x + y * y + z * z <= reach * reach {
                        chunks.push(chunk(cx + x, cy + y, cz + z));
                    }
                }
            }
        }
        chunks
    }

    /// The six chunks beside `pos`.
    fn neighbours(pos: ChunkPos) -> [ChunkPos; 6] {
        [
            [-1, 0, 0],
            [1, 0, 0],
            [0, -1, 0],
            [0, 1, 0],
            [0, 0, -1],
            [0, 0, 1],
        ]
        .map(|offset| offset_from(pos, offset).expect("in range"))
    }

    /// Three blocks, and their ids.
    fn blocks() -> (BlockRegistry, [BlockId; 3]) {
        let mut builder = RegistryBuilder::new();
        let ids = ["test:grass", "test:dirt", "test:stone"].map(|name| {
            let properties = BlockProperties {
                color: [0.5; 3],
                opaque: true,
                textures: None,
            };
            builder.register(name, properties).expect("a new name")
        });
        (builder.build(), ids.map(api_block))
    }

    /// Flat terrain far above the chunks of these tests, so that each one
    /// generated is full of `rock` and so shows in the world.
    fn solid(rock: BlockId) -> WorldGenDef {
        WorldGenDef {
            seed: 1,
            land: crate::Land::Hills(TerrainDef {
                base_height: 1000.0,
                amplitude: 0.0,
                wavelength: 64.0,
                octaves: 1,
                roughness: 0.5,
                soil_depth: 3,
                surface: rock,
                soil: rock,
                rock,
            }),
            stages: Vec::new(),
        }
    }

    /// Terrain so steep that most chunks near height 0 are of more than one
    /// block.
    fn steep(rock: BlockId) -> WorldGenDef {
        let mut def = solid(rock);
        hills_of(&mut def).base_height = 0.0;
        hills_of(&mut def).amplitude = 4096.0;
        def
    }

    /// A world with inline jobs, so that a test decides when each one runs.
    struct Fixture {
        jobs: Jobs,
        world: WorldState,
        ids: [BlockId; 3],
    }

    impl Fixture {
        fn new() -> Self {
            let jobs = Jobs::inline();
            let (registry, ids) = blocks();
            let world = WorldState::new(registry, &jobs);
            Self { jobs, world, ids }
        }

        /// What a tick does around `Game::tick`, which here is `game`.
        fn tick<R>(&mut self, game: impl FnOnce(&mut WorldState) -> R) -> R {
            self.world.receive_chunks();
            let result = game(&mut self.world);
            self.world.update_stream();
            result
        }

        fn stream(&mut self, rock: BlockId, area: StreamArea) {
            self.tick(|world| world.stream(&solid(rock), &area))
                .expect("valid");
        }

        /// Streams and loads everything.
        fn load(&mut self, rock: BlockId, area: StreamArea) {
            self.stream(rock, area);
            self.world.finish_loading();
        }

        fn loaded(&self) -> Vec<ChunkPos> {
            self.world.streaming().loaded.keys().copied().collect()
        }

        fn chunk_positions(&self) -> Vec<ChunkPos> {
            self.world.inner().chunks().map(|(pos, _)| pos).collect()
        }

        /// The loaded chunks that are stored as an array of blocks.
        fn mixed(&self) -> usize {
            let chunks = self.world.inner().chunks();
            chunks.filter(|(_, c)| c.uniform().is_none()).count()
        }
    }

    #[test]
    fn an_order_writes_loaded_chunks_at_once_and_the_others_when_they_arrive() {
        let mut f = Fixture::new();
        let [grass, _, stone] = f.ids;
        f.load(stone, around(0, 0, 0, 1));
        // From the centre to far past what is loaded.
        let (near, far) = (WorldPos::new(5, 5, 5), WorldPos::new(200, 5, 5));
        f.tick(|world| {
            world.fill(&Fill {
                shape: Shape::Box {
                    from: near,
                    to: far,
                },
                block: grass,
                over: Over::Any,
            })
        })
        .expect("a box within the limit");
        assert_eq!(f.world.block(near), grass);
        assert!(!f.world.is_loaded(far));
        assert_eq!(f.world.block(far), BlockId::AIR);

        // The chunk leaves and comes back with the order, and the one that was
        // not loaded comes with it too.
        f.load(stone, around(6, 0, 0, 1));
        assert!(!f.world.is_loaded(near));
        assert_eq!(f.world.block(far), grass);
        f.load(stone, around(0, 0, 0, 1));
        assert_eq!(f.world.block(near), grass);
        // The one that was owed came into the world unsaved, so it was saved
        // as it left.
        assert!(!f.world.is_loaded(far));
        f.load(stone, around(6, 0, 0, 1));
        assert_eq!(f.world.block(far), grass);
    }

    #[test]
    fn a_chunk_an_order_did_not_change_is_not_saved() {
        let mut f = Fixture::new();
        let [grass, _, stone] = f.ids;
        f.load(stone, around(0, 0, 0, 1));
        let order = |over| Fill {
            shape: Shape::Ball {
                center: WorldPos::new(5, 5, 5),
                radius: 2,
            },
            block: grass,
            over,
        };
        let version = f.world.inner().version();
        f.tick(|world| world.fill(&order(Over::Only(vec![grass]))))
            .expect("declared");
        assert_eq!(f.world.inner().version(), version);
        assert!(f.world.streaming().unsaved.is_empty());
        f.tick(|world| world.fill(&order(Over::Any)))
            .expect("declared");
        assert_eq!(f.world.streaming().unsaved.len(), 1);
    }

    #[test]
    fn chunks_load_nearest_first_in_three_axes_and_unload_past_the_margin() {
        let mut f = Fixture::new();
        let stone = f.ids[2];
        f.stream(stone, around(0, 0, 0, 2));
        assert!(f.loaded().is_empty(), "no job has run");

        // Inline jobs run one at a time, so each tick takes one chunk.
        let mut order = Vec::new();
        while f.jobs.run_one() {
            let before = f.loaded();
            f.tick(|_| ());
            let new: Vec<ChunkPos> = f
                .loaded()
                .into_iter()
                .filter(|c| !before.contains(c))
                .collect();
            assert_eq!(new.len(), 1);
            order.push(new[0]);
        }
        let distance = |c: &ChunkPos| {
            let [x, y, z] = [c.x(), c.y(), c.z()];
            (x * x + y * y + z * z, x, y, z)
        };
        assert_eq!(order[0], chunk(0, 0, 0));
        assert!(order.is_sorted_by_key(distance), "{order:?}");
        assert_eq!(f.loaded(), ball([0, 0, 0], 3), "the radius and one more");
        assert_eq!(f.chunk_positions(), ball([0, 0, 0], 3));

        // One chunk over in y: what is within radius + 2 = 4 stays.
        f.load(stone, around(0, 1, 0, 2));
        assert!(f.world.is_loaded(block_of(0, -3, 0)), "4 from the centre");
        // Two over: (0, -3, 0) is 5 away, and leaves with its blocks.
        f.load(stone, around(0, 2, 0, 2));
        assert!(!f.world.is_loaded(block_of(0, -3, 0)));
        assert!(!f.chunk_positions().contains(&chunk(0, -3, 0)));
        for c in f.loaded() {
            assert!(ball([0, 2, 0], 4).contains(&c), "{c:?}");
        }
        for c in ball([0, 2, 0], 3) {
            assert!(f.loaded().contains(&c), "{c:?}");
        }
    }

    /// The registry of [`blocks`] and `test:new` after them, and the latter.
    fn with_a_new_block() -> (BlockRegistry, BlockId) {
        let (old, _) = blocks();
        let mut builder = RegistryBuilder::new();
        let mut new = None;
        for name in ["test:grass", "test:dirt", "test:stone", "test:new"] {
            let properties = *old
                .properties(old.id("test:grass").expect("declared"))
                .expect("declared");
            new = Some(builder.register(name, properties).expect("a new name"));
        }
        (builder.build(), api_block(new.expect("registered")))
    }

    #[test]
    fn a_block_added_by_a_reload_survives_leaving_and_coming_back() {
        let mut f = Fixture::new();
        let rock = f.ids[2];
        let area = around(0, 0, 0, 1);
        f.load(rock, area);
        let (registry, new) = with_a_new_block();
        f.world.reload(registry, 0, &[], &[]);
        let pos = block_of(0, 0, 0);
        f.world.set_block(pos, new).expect("loaded");
        f.load(rock, around(20, 0, 0, 1));
        assert!(!f.world.is_loaded(pos));
        // The job that decodes the edit needs the new name.
        f.load(rock, area);
        assert_eq!(f.world.block(pos), new);
    }

    #[test]
    fn a_saved_edit_decoded_across_a_reload_arrives_as_it_was_saved() {
        let mut f = Fixture::new();
        let [grass, _, rock] = f.ids;
        let area = around(0, 0, 0, 1);
        f.load(rock, area);
        let pos = block_of(0, 0, 0);
        f.world.set_block(pos, grass).expect("loaded");
        f.load(rock, around(20, 0, 0, 1));
        // Back: the jobs that decode the edit are submitted and not run.
        f.stream(rock, area);
        assert!(!f.world.streaming().generating.is_empty());
        assert!(!f.world.is_loaded(pos));

        f.world.reload(with_a_new_block().0, 0, &[], &[]);
        f.world.finish_loading();
        assert_eq!(f.world.block(pos), grass);
        assert_eq!(f.world.block(block_of(0, -1, 0)), rock);
    }

    #[test]
    fn each_chunk_within_the_radius_has_its_six_neighbours() {
        let mut f = Fixture::new();
        let stone = f.ids[2];
        for [x, y, z] in [[0, 0, 0], [3, -2, 1], [-1, -7, 4]] {
            f.load(stone, around(x, y, z, 4));
            for pos in ball([x, y, z], 4) {
                for side in neighbours(pos) {
                    assert!(
                        f.world.is_loaded(api_pos(side.origin())),
                        "{pos:?} {side:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn only_a_write_of_the_games_is_above_when_its_chunk_arrived() {
        let mut f = Fixture::new();
        let rock = f.ids[2];
        let origin = chunk(0, 0, 0);
        // Without a stream, everything is there from the start.
        assert_eq!(f.world.arrived(origin), Some(0));
        let area = around(0, 0, 0, 1);
        f.stream(rock, area);
        assert_eq!(f.world.arrived(origin), None);
        f.world.finish_loading();
        let version = |world: &WorldState| world.inner().chunk(origin).expect("full").version();
        assert!(version(&f.world) <= f.world.arrived(origin).expect("loaded"));

        f.world
            .set_block(block_of(0, 0, 0), BlockId::AIR)
            .expect("loaded");
        assert!(version(&f.world) > f.world.arrived(origin).expect("loaded"));

        // Out and back: the saved edit comes back as part of what arrived.
        f.load(rock, around(20, 0, 0, 1));
        assert_eq!(f.world.arrived(origin), None);
        f.load(rock, area);
        assert_eq!(f.world.block(block_of(0, 0, 0)), BlockId::AIR);
        assert!(version(&f.world) <= f.world.arrived(origin).expect("loaded"));
    }

    #[test]
    fn single_block_chunks_are_free_and_256_are_generated_at_once() {
        let mut f = Fixture::new();
        let stone = f.ids[2];
        f.stream(stone, around(0, 0, 0, 8));
        assert_eq!(f.world.streaming().generating.len(), 256);
        f.jobs.run_pending(Duration::MAX);
        f.tick(|_| ());
        assert_eq!(f.loaded().len(), 256, "all rock: none counts");
        assert_eq!(f.world.chunks_generated(), 256);
        // Those taken made room for as many.
        assert_eq!(f.world.streaming().generating.len(), 256);
        assert!(f.world.streaming().job_time() > Duration::ZERO);
    }

    #[test]
    fn a_tick_takes_at_most_64_mixed_chunks() {
        let mut f = Fixture::new();
        let stone = f.ids[2];
        let def = steep(stone);
        let area = around(0, 0, 0, 8);
        f.tick(|world| world.stream(&def, &area)).expect("valid");
        f.jobs.run_pending(Duration::MAX);
        f.tick(|_| ());
        assert_eq!(f.mixed(), 64);
        // The rest of the 256 results wait for the next ticks.
        assert!(f.world.chunks_generated() < 256);
        f.tick(|_| ());
        assert!(f.mixed() > 64, "{}", f.mixed());
    }

    #[test]
    fn dropped_results_are_all_taken_at_once() {
        let mut f = Fixture::new();
        let stone = f.ids[2];
        let def = steep(stone);
        f.tick(|world| world.stream(&def, &around(0, 0, 0, 8)))
            .expect("valid");
        f.jobs.run_pending(Duration::MAX);
        // Far away before the results are taken: none is wanted.
        f.world.stream(&def, &around(100, 0, 0, 8)).expect("valid");
        f.tick(|_| ());
        assert!(f.loaded().is_empty());
        assert_eq!(f.world.chunks_generated(), 256, "none counted");
    }

    #[test]
    fn going_down_and_back_up_reloads_nothing_within_the_margin() {
        let mut f = Fixture::new();
        let stone = f.ids[2];
        f.load(stone, around(0, 0, 0, 3));
        f.load(stone, around(0, -1, 0, 3));
        let generated = f.world.chunks_generated();
        let version = f.world.inner().version();
        for y in [0, -1, 0, -1] {
            f.load(stone, around(0, y, 0, 3));
        }
        assert_eq!(f.world.chunks_generated(), generated);
        assert_eq!(f.world.inner().version(), version);
    }

    #[test]
    fn edits_far_below_and_above_survive_a_long_flight_away_and_back() {
        let mut f = Fixture::new();
        let [grass, _, stone] = f.ids;
        let edits = [WorldPos::new(1, -5000, 1), WorldPos::new(1, 5000, 1)];
        let area = |center: WorldPos, chunks: i64| StreamArea {
            center: WorldPos::new(center.x + chunks * SIZE, center.y, center.z),
            radius: 2,
        };
        for edit in edits {
            f.load(stone, area(edit, 0));
            f.world.set_block(edit, grass).expect("loaded");
        }
        for edit in edits {
            f.load(stone, area(edit, 0));
            for chunks in (4..=40).step_by(4) {
                f.load(stone, area(edit, chunks));
            }
            assert!(!f.world.is_loaded(edit));
            assert_eq!(f.world.block(edit), BlockId::AIR, "not in memory");
            for chunks in (0..40).rev().step_by(4) {
                f.load(stone, area(edit, chunks));
            }
            f.load(stone, area(edit, 0));
            assert_eq!(f.world.block(edit), grass, "{edit:?}");
        }
    }

    #[test]
    fn a_chunk_dug_to_air_stays_air() {
        let mut f = Fixture::new();
        let stone = f.ids[2];
        let area = around(0, 0, 0, 2);
        f.load(stone, area);
        let emptied = chunk(1, 0, 0);
        let all_air: Vec<(WorldPos, BlockId)> =
            Chunk::blocks(f.world.inner().chunk(emptied).expect("loaded"))
                .map(|(local, _)| (api_pos(emptied.block(local)), BlockId::AIR))
                .collect();
        f.world.set_blocks(&all_air).expect("loaded");

        f.load(stone, around(50, 0, 0, 2));
        assert!(f.chunk_positions().iter().all(|p| p.x() > 10));
        f.load(stone, area);
        assert!(f.world.is_loaded(api_pos(emptied.origin())));
        // All air, which the world holds as no chunk at all.
        assert!(f.world.inner().chunk(emptied).is_none());
        assert_eq!(f.world.block(api_pos(emptied.origin())), BlockId::AIR);
    }

    #[test]
    fn writes_to_chunks_not_loaded_are_refused_whole() {
        let mut f = Fixture::new();
        let [grass, _, stone] = f.ids;
        let early = WorldPos::new(1000, 0, 0);
        // Without a stream everywhere is loaded.
        assert!(f.world.is_loaded(early));
        f.world.set_block(early, grass).unwrap();

        // The first request removes what was written before it.
        f.stream(stone, around(0, 0, 0, 2));
        assert_eq!(f.world.inner().chunks().count(), 0);
        let near = block_of(0, 0, 0);
        assert!(!f.world.is_loaded(near), "not arrived yet");
        assert_eq!(
            f.world.set_block(near, grass),
            Err(EditError::NotLoaded(near))
        );

        f.world.finish_loading();
        assert!(f.world.is_loaded(near));
        let far = block_of(0, 20, 0);
        let version = f.world.inner().version();
        assert_eq!(
            f.world.set_blocks(&[(near, grass), (far, grass)]),
            Err(EditError::NotLoaded(far))
        );
        assert_eq!(f.world.inner().version(), version, "nothing written");
        assert_eq!(f.world.block(near), stone);
        // The first entry that is wrong gives the error.
        let foreign = foreign_block();
        assert_eq!(
            f.world.set_blocks(&[(near, foreign), (far, grass)]),
            Err(EditError::UnknownBlock(foreign))
        );
        assert_eq!(
            f.world.set_blocks(&[(far, grass), (near, foreign)]),
            Err(EditError::NotLoaded(far))
        );
    }

    /// The fifth id of a larger registry, which names nothing in [`blocks`].
    fn foreign_block() -> BlockId {
        let mut builder = RegistryBuilder::new();
        ["a:a", "a:b", "a:c", "a:d"].map(|name| {
            let properties = BlockProperties {
                color: [0.0; 3],
                opaque: true,
                textures: None,
            };
            api_block(builder.register(name, properties).expect("a new name"))
        })[3]
    }

    #[test]
    fn a_new_revision_replaces_everything_and_leaves_the_edits_behind() {
        let mut f = Fixture::new();
        let [grass, dirt, stone] = f.ids;
        // An edit of a chunk that left.
        f.load(stone, around(20, 0, 0, 2));
        let gone = block_of(20, 0, 0);
        f.world.set_block(gone, grass).unwrap();
        // Half loaded, with chunks in flight, and edited.
        f.stream(stone, around(0, 0, 0, 2));
        for _ in 0..40 {
            f.jobs.run_one();
        }
        f.tick(|_| ());
        let near = block_of(0, 0, 0);
        f.world.set_blocks(&[(near, grass)]).unwrap();
        assert!(!f.world.streaming().generating.is_empty());

        f.load(dirt, around(0, 0, 0, 2));
        assert_eq!(f.loaded(), ball([0, 0, 0], 3));
        for (pos, chunk) in f.world.inner().chunks() {
            assert!(
                chunk.blocks().all(|(_, id)| api_block(id) == dirt),
                "{pos:?}"
            );
        }
        assert_eq!(f.chunk_positions(), ball([0, 0, 0], 3));
        // Another terrain starts without edits.
        f.load(dirt, around(20, 0, 0, 2));
        assert_eq!(f.world.block(gone), dirt);
        // The first one still has both.
        f.load(stone, around(20, 0, 0, 2));
        assert_eq!(f.world.block(gone), grass);
        f.load(stone, around(0, 0, 0, 2));
        assert_eq!(f.world.block(near), grass);
    }

    #[test]
    fn an_edit_survives_its_chunk_leaving_and_another_terrain_and_back() {
        let mut f = Fixture::new();
        let [grass, dirt, stone] = f.ids;
        let area = around(0, 0, 0, 2);
        let away = around(30, 0, 0, 2);
        let edit = block_of(0, 0, 0);
        f.load(stone, area);
        f.world.set_block(edit, grass).unwrap();

        f.load(stone, away);
        assert!(!f.world.is_loaded(edit));
        f.load(stone, area);
        assert_eq!(f.world.block(edit), grass);

        f.load(dirt, area);
        assert_eq!(f.world.block(edit), dirt, "the other terrain has none");
        // An edit of the other one stays there, at the same position.
        f.world.set_block(edit, BlockId::AIR).unwrap();
        f.load(stone, area);
        assert_eq!(f.world.block(edit), grass);
        f.load(dirt, area);
        assert_eq!(f.world.block(edit), BlockId::AIR);

        // Changed, saved, and back, again: the newer edit is the one kept.
        f.load(stone, area);
        f.world.set_block(edit, dirt).unwrap();
        f.load(stone, away);
        f.load(stone, area);
        assert_eq!(f.world.block(edit), dirt);
    }

    #[test]
    fn an_edit_of_a_chunk_still_showing_the_old_terrain_goes_to_it() {
        let mut f = Fixture::new();
        let [grass, dirt, stone] = f.ids;
        let area = around(0, 0, 0, 2);
        f.load(stone, area);
        // The new definition is asked for, and no job run.
        f.stream(dirt, area);
        let edit = block_of(0, 0, 0);
        assert_eq!(f.world.block(edit), stone);
        f.world.set_block(edit, grass).unwrap();

        f.load(dirt, area);
        assert_eq!(f.world.block(edit), dirt);
        f.load(stone, area);
        assert_eq!(f.world.block(edit), grass);
    }

    #[test]
    fn going_to_another_terrain_and_back_before_a_job_is_done_keeps_the_edit() {
        let mut f = Fixture::new();
        let [grass, dirt, stone] = f.ids;
        let area = around(0, 0, 0, 2);
        let edit = block_of(0, 0, 0);
        f.load(stone, area);
        f.world.set_block(edit, grass).unwrap();

        // Its jobs for the other terrain are submitted, and arrive afterwards.
        f.stream(dirt, area);
        assert!(!f.world.streaming().generating.is_empty());
        f.stream(stone, area);
        f.world.finish_loading();
        assert_eq!(f.world.block(edit), grass);
        for (pos, chunk) in f.world.inner().chunks() {
            let rock = |(_, id)| [stone, grass].contains(&api_block(id));
            assert!(chunk.blocks().all(rock), "{pos:?}");
        }

        // The same with the edit's chunk not loaded: A, B, A with no job done
        // while the chunk is on its way.
        f.load(stone, around(30, 0, 0, 2));
        f.stream(stone, area);
        f.stream(dirt, area);
        f.stream(stone, area);
        f.world.finish_loading();
        assert_eq!(f.world.block(edit), grass);
    }

    #[test]
    fn the_first_stream_forgets_what_was_written_before_it() {
        let mut f = Fixture::new();
        let [grass, _, stone] = f.ids;
        let early = block_of(0, 0, 0);
        f.world.set_block(early, grass).unwrap();
        assert_eq!(f.world.streaming().unsaved.len(), 1);

        f.load(stone, around(0, 0, 0, 1));
        assert!(f.world.streaming().unsaved.is_empty());
        assert_eq!(f.world.block(early), stone);
        f.load(stone, around(30, 0, 0, 1));
        f.load(stone, around(0, 0, 0, 1));
        assert_eq!(f.world.block(early), stone);
    }

    #[test]
    fn the_record_of_a_definition_names_every_setting() {
        let (registry, [grass, dirt, stone]) = blocks();
        let mut def = WorldGenDef {
            seed: 7,
            land: crate::Land::Hills(TerrainDef {
                base_height: -0.0,
                amplitude: 56.0,
                wavelength: 160.0,
                octaves: 5,
                roughness: 0.5,
                soil_depth: 3,
                surface: grass,
                soil: dirt,
                rock: stone,
            }),
            stages: Vec::new(),
        };
        let number = |name: &str, value| (name.to_owned(), Setting::F32(value));
        let whole = |name: &str, value| (name.to_owned(), Setting::U32(value));
        let block = |name: &str, of: &str| (name.to_owned(), Setting::Block(of.to_owned()));
        let expected = TerrainRecord {
            generator: GENERATOR_VERSION,
            seed: 7,
            settings: vec![
                number("terrain.amplitude", 56.0),
                number("terrain.base_height", 0.0),
                whole("terrain.octaves", 5),
                block("terrain.rock", "test:stone"),
                number("terrain.roughness", 0.5),
                block("terrain.soil", "test:dirt"),
                whole("terrain.soil_depth", 3),
                block("terrain.surface", "test:grass"),
                number("terrain.wavelength", 160.0),
            ],
        };
        let record_of = |def: &WorldGenDef| terrain_record(&engine_def(&registry, def), &registry);
        let record = record_of(&def);
        assert_eq!(record, expected);
        // Minus zero is written as zero.
        let bits = |record: &TerrainRecord| match record.settings[1].1 {
            Setting::F32(v) => v.to_bits(),
            _ => panic!("a number"),
        };
        assert_eq!(bits(&record), 0);
        hills_of(&mut def).base_height = 0.0;
        assert_eq!(bits(&record_of(&def)), 0);
    }

    /// The engine's ids of the Game API's.
    fn engine_ids(registry: &BlockRegistry, ids: [BlockId; 3]) -> [hive_world::BlockId; 3] {
        let def = engine_def(registry, &hills(ids));
        let Land::Hills(land) = def.land else {
            panic!("hills");
        };
        [land.surface, land.soil, land.rock]
    }

    /// A world of two biomes, one with high ground.
    fn two_biomes([surface, soil, rock]: [hive_world::BlockId; 3]) -> hive_worldgen::WorldGenDef {
        let land = hive_worldgen::TerrainDef {
            base_height: 64.0,
            amplitude: 10.0,
            wavelength: 160.0,
            octaves: 4,
            roughness: 0.5,
            soil_depth: 3,
            surface,
            soil,
            rock,
        };
        let biome = |name: &str, temperature, humidity| hive_worldgen::Biome {
            name: name.to_owned(),
            temperature,
            humidity,
            land,
            high: None,
        };
        let mut high = biome("test:b", 0.25, 0.75);
        high.high = Some(HighGround {
            from: 90.0,
            surface: soil,
            soil: rock,
        });
        hive_worldgen::WorldGenDef {
            seed: 7,
            land: Land::Biomes {
                layout: BiomeLayout {
                    size: 1024.0,
                    blend: 0.12,
                    trees: 0.0,
                    sea: None,
                },
                biomes: hive_worldgen::Biomes::new(vec![high, biome("test:a", 0.5, -0.0)]),
                trees: Trees::default(),
            },
        }
    }

    #[test]
    fn the_record_of_biomes_names_every_setting() {
        let (registry, ids) = blocks();
        let record = terrain_record(&two_biomes(engine_ids(&registry, ids)), &registry);
        let mut names: Vec<_> = record
            .settings
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        names.sort_unstable();
        let nine = [
            "amplitude",
            "base_height",
            "humidity",
            "octaves",
            "rock",
            "roughness",
            "soil",
            "soil_depth",
            "surface",
            "temperature",
            "wavelength",
        ];
        let mut expected: Vec<String> = ["test:a", "test:b"]
            .iter()
            .flat_map(|biome| nine.iter().map(move |n| format!("biome.{biome}.{n}")))
            .collect();
        expected.extend(["from", "soil", "surface"].map(|n| format!("biome.test:b.high.{n}")));
        expected.extend(["biomes.blend", "biomes.size"].map(str::to_owned));
        expected.sort_unstable();
        assert_eq!(names, expected);
        assert_eq!(record.seed, 7);
    }

    #[test]
    fn the_record_of_biomes_changes_with_each_setting() {
        let (registry, ids) = blocks();
        let base = two_biomes(engine_ids(&registry, ids));
        let record = |def: &hive_worldgen::WorldGenDef| {
            // Through a save, which tells terrains apart.
            let mut save = Save::new();
            let first = save.terrain(terrain_record(&base, &registry));
            save.terrain(terrain_record(def, &registry)) != first
        };
        assert!(!record(&base.clone()));

        let Land::Biomes { layout, biomes, .. } = &base.land else {
            panic!("biomes");
        };
        let with = |layout: BiomeLayout, change: &dyn Fn(&mut Vec<hive_worldgen::Biome>)| {
            let mut list = biomes.as_slice().to_vec();
            change(&mut list);
            hive_worldgen::WorldGenDef {
                seed: base.seed,
                land: Land::Biomes {
                    layout,
                    biomes: hive_worldgen::Biomes::new(list),
                    trees: Trees::default(),
                },
            }
        };
        let layout = *layout;
        assert!(record(&with(
            BiomeLayout {
                size: 512.0,
                ..layout
            },
            &|_| ()
        )));
        assert!(record(&with(
            BiomeLayout {
                blend: 0.5,
                ..layout
            },
            &|_| ()
        )));
        let changes: [fn(&mut Vec<hive_worldgen::Biome>); 15] = [
            |b| b[0].name = "test:c".to_owned(),
            |b| b[0].temperature = 0.75,
            |b| b[0].humidity = 0.5,
            |b| b[0].land.base_height = 1.0,
            |b| b[0].land.amplitude = 1.0,
            |b| b[0].land.wavelength = 1.0,
            |b| b[0].land.octaves = 1,
            |b| b[0].land.roughness = 0.0,
            |b| b[0].land.soil_depth = 0,
            |b| b[0].land.surface = b[0].land.rock,
            |b| b[0].land.soil = b[0].land.rock,
            |b| b[0].land.rock = b[0].land.soil,
            |b| b[1].high = None,
            |b| b[1].high.as_mut().expect("high").from = 91.0,
            |b| {
                let high = b[1].high.as_mut().expect("high");
                std::mem::swap(&mut high.surface, &mut high.soil);
            },
        ];
        for (i, change) in changes.iter().enumerate() {
            assert!(record(&with(layout, change)), "change {i}");
        }
        let mut seeded = base.clone();
        seeded.seed += 1;
        assert!(record(&seeded));
    }

    /// Two trees, one with a cone and one with no crown, in the world of
    /// [`two_biomes`].
    fn two_trees(ids: [hive_world::BlockId; 3]) -> Vec<Tree> {
        let [a, b, c] = ids;
        vec![
            Tree {
                name: "test:pine".to_owned(),
                trunk: a,
                height: [3, 5],
                crown: Some(Crown {
                    leaves: b,
                    shape: CrownShape::Cone {
                        radius: 3,
                        height: 8,
                    },
                }),
                spacing: 4,
                on: vec![c, a],
                grows: vec![("test:a".to_owned(), 2.0), ("test:b".to_owned(), 5.0)],
            },
            Tree {
                name: "test:post".to_owned(),
                trunk: c,
                height: [1, 1],
                crown: None,
                spacing: 6,
                on: Vec::new(),
                grows: vec![("test:b".to_owned(), 1.0)],
            },
        ]
    }

    /// [`two_biomes`] with `trees` and the factor `factor`.
    fn with_trees(
        ids: [hive_world::BlockId; 3],
        factor: f32,
        trees: Vec<Tree>,
    ) -> hive_worldgen::WorldGenDef {
        let mut def = two_biomes(ids);
        let Land::Biomes {
            layout,
            biomes,
            trees: list,
        } = &mut def.land
        else {
            panic!("biomes");
        };
        layout.trees = factor;
        *list = Trees::new(trees, biomes);
        def.clamped()
    }

    #[test]
    fn the_record_of_trees_names_every_setting() {
        let (registry, ids) = blocks();
        let ids = engine_ids(&registry, ids);
        let record = terrain_record(&with_trees(ids, 1.5, two_trees(ids)), &registry);
        let trees: BTreeMap<&str, &Setting> = record
            .settings
            .iter()
            .filter(|(name, _)| name.starts_with("tree.") || name == "biomes.trees")
            .map(|(name, value)| (name.as_str(), value))
            .collect();
        let names: Vec<&str> = trees.keys().copied().collect();
        let pine = [
            "crown.height",
            "crown.leaves",
            "crown.radius",
            "crown.shape",
            "grows.test:a",
            "grows.test:b",
            "height.max",
            "height.min",
            "on.0",
            "on.1",
            "spacing",
            "trunk",
        ]
        .map(|n| format!("tree.test:pine.{n}"));
        let post = [
            "grows.test:b",
            "height.max",
            "height.min",
            "spacing",
            "trunk",
        ]
        .map(|n| format!("tree.test:post.{n}"));
        let mut expected = vec!["biomes.trees".to_owned()];
        expected.extend(pine);
        expected.extend(post);
        assert_eq!(names, expected);
        assert_eq!(trees["biomes.trees"], &Setting::F32(1.5));
        assert_eq!(trees["tree.test:pine.crown.shape"], &Setting::U32(1));
        // The surfaces go by name, not by id.
        let mut surfaces = [ids[0], ids[2]].map(|id| registry.name(id).expect("declared"));
        surfaces.sort_unstable();
        for (n, name) in surfaces.into_iter().enumerate() {
            let key = format!("tree.test:pine.on.{n}");
            assert_eq!(trees[key.as_str()], &Setting::Block(name.to_owned()));
        }
    }

    /// [`two_biomes`] with a sea.
    fn with_sea(ids: [hive_world::BlockId; 3], sea: Sea) -> hive_worldgen::WorldGenDef {
        let mut def = two_biomes(ids);
        let Land::Biomes { layout, .. } = &mut def.land else {
            panic!("biomes");
        };
        layout.sea = Some(sea);
        def.clamped()
    }

    fn a_sea([surface, soil, rock]: [hive_world::BlockId; 3]) -> Sea {
        Sea {
            level: 62.0,
            share: 0.4,
            size: 3000.0,
            coast: 160.0,
            depth: 30.0,
            beach_height: 2,
            water: surface,
            floor: soil,
            beach: rock,
        }
    }

    #[test]
    fn the_record_of_a_sea_adds_its_nine_settings() {
        let (registry, ids) = blocks();
        let ids = engine_ids(&registry, ids);
        let dry = terrain_record(&two_biomes(ids), &registry);
        let record = terrain_record(&with_sea(ids, a_sea(ids)), &registry);
        let added: BTreeMap<&str, &Setting> = record
            .settings
            .iter()
            .filter(|setting| !dry.settings.contains(setting))
            .map(|(name, value)| (name.as_str(), value))
            .collect();
        assert_eq!(record.settings.len(), dry.settings.len() + 9);
        let named = |block: hive_world::BlockId| {
            Setting::Block(registry.name(block).expect("declared").to_owned())
        };
        let expected = [
            ("beach", named(ids[2])),
            ("beach_height", Setting::U32(2)),
            ("coast", Setting::F32(160.0)),
            ("depth", Setting::F32(30.0)),
            ("floor", named(ids[1])),
            ("level", Setting::F32(62.0)),
            ("share", Setting::F32(0.4)),
            ("size", Setting::F32(3000.0)),
            ("water", named(ids[0])),
        ]
        .map(|(name, value)| (format!("biomes.sea.{name}"), value));
        assert_eq!(added.len(), expected.len());
        for (name, value) in &expected {
            assert_eq!(added[name.as_str()], value, "{name}");
        }
        // A sea that covers nothing is none, and a sea of air is named.
        let none = Sea {
            share: 0.0,
            ..a_sea(ids)
        };
        assert_eq!(terrain_record(&with_sea(ids, none), &registry), dry);
        let dry_bed = Sea {
            water: hive_world::BlockId::AIR,
            ..a_sea(ids)
        };
        let record = terrain_record(&with_sea(ids, dry_bed), &registry);
        assert_eq!(record.settings.len(), dry.settings.len() + 9);
    }

    #[test]
    fn the_record_of_a_sea_changes_with_each_setting() {
        let (registry, ids) = blocks();
        let ids = engine_ids(&registry, ids);
        let base = with_sea(ids, a_sea(ids));
        let differs = |def: &hive_worldgen::WorldGenDef| {
            let mut save = Save::new();
            let first = save.terrain(terrain_record(&base, &registry));
            save.terrain(terrain_record(def, &registry)) != first
        };
        assert!(!differs(&with_sea(ids, a_sea(ids))));
        assert!(differs(&two_biomes(ids)));
        let changes: [fn(&mut Sea); 9] = [
            |s| s.level = 63.0,
            |s| s.share = 0.5,
            |s| s.size = 2000.0,
            |s| s.coast = 80.0,
            |s| s.depth = 31.0,
            |s| s.beach_height = 3,
            |s| s.water = s.floor,
            |s| s.floor = s.water,
            |s| s.beach = s.water,
        ];
        for (i, change) in changes.iter().enumerate() {
            let mut sea = a_sea(ids);
            change(&mut sea);
            assert!(differs(&with_sea(ids, sea)), "change {i}");
        }
    }

    #[test]
    fn without_trees_the_record_is_that_of_the_land_alone() {
        let (registry, ids) = blocks();
        let ids = engine_ids(&registry, ids);
        let alone = terrain_record(&two_biomes(ids), &registry);
        for def in [
            with_trees(ids, 1.0, Vec::new()),
            with_trees(ids, 0.0, two_trees(ids)),
        ] {
            assert_eq!(terrain_record(&def, &registry), alone);
        }
    }

    #[test]
    fn the_record_of_trees_changes_with_each_setting_and_not_with_their_order() {
        let (registry, ids) = blocks();
        let ids = engine_ids(&registry, ids);
        let base = with_trees(ids, 1.0, two_trees(ids));
        let differs = |def: &hive_worldgen::WorldGenDef| {
            let mut save = Save::new();
            let first = save.terrain(terrain_record(&base, &registry));
            save.terrain(terrain_record(def, &registry)) != first
        };
        let mut reversed = two_trees(ids);
        reversed.reverse();
        reversed[1].on.reverse();
        reversed[1].grows.reverse();
        assert!(!differs(&with_trees(ids, 1.0, reversed)));
        assert!(differs(&with_trees(ids, 2.0, two_trees(ids))));
        assert!(differs(&with_trees(ids, 0.0, two_trees(ids))));

        // The first is the pine.
        let changes: [fn(&mut Vec<Tree>); 14] = [
            |t| t[0].name = "test:fir".to_owned(),
            |t| t[0].trunk = t[1].trunk,
            |t| t[0].height[0] = 4,
            |t| t[0].height[1] = 6,
            |t| t[0].spacing = 5,
            |t| t[0].on.truncate(1),
            |t| t[0].grows[0].1 = 3.0,
            |t| t[0].grows.truncate(1),
            |t| t[0].crown.as_mut().expect("crown").leaves = t[0].trunk,
            |t| {
                t[0].crown.as_mut().expect("crown").shape = CrownShape::Cone {
                    radius: 4,
                    height: 8,
                };
            },
            |t| {
                t[0].crown.as_mut().expect("crown").shape = CrownShape::Cone {
                    radius: 3,
                    height: 9,
                };
            },
            |t| {
                t[0].crown.as_mut().expect("crown").shape = CrownShape::Ball { radius: 3 };
            },
            |t| t[0].crown = None,
            |t| {
                t.pop();
            },
        ];
        for (i, change) in changes.iter().enumerate() {
            let mut trees = two_trees(ids);
            change(&mut trees);
            assert!(differs(&with_trees(ids, 1.0, trees)), "change {i}");
        }
    }

    /// As many stages as a game may declare, with as many values, all with names
    /// as long as they may be.
    fn most_stages() -> (Vec<StageDef>, Vec<StageUse>) {
        let declared = |i| StageDef {
            name: format!("test:{}{i:03}", "n".repeat(120)),
            version: u32::MAX,
            values: (0..16)
                .map(|v| format!("{}{v:02}", "v".repeat(62)))
                .collect(),
            ..StageDef::default()
        };
        let uses = (0..32).map(|i| used(i, Place::BeforeTrees, &[1.0; 16]));
        ((0..32).map(declared).collect(), uses.collect())
    }

    #[test]
    fn the_largest_record_is_written_and_read_back() {
        let (registry, ids) = {
            let mut builder = RegistryBuilder::new();
            let ids: Vec<hive_world::BlockId> = (0..16)
                .map(|i| {
                    let properties = BlockProperties {
                        color: [0.5; 3],
                        opaque: true,
                        textures: None,
                    };
                    // As long as a name may be.
                    let name = format!("test:{}{i:02}", "b".repeat(121));
                    builder.register(&name, properties).expect("a new name")
                })
                .collect();
            (builder.build(), ids)
        };
        let long = |i: usize| format!("test:{}{i:03}", "n".repeat(120));
        let biomes: Vec<hive_worldgen::Biome> = (0..256)
            .map(|i| hive_worldgen::Biome {
                name: long(i),
                temperature: 0.5,
                humidity: 0.5,
                land: hive_worldgen::TerrainDef {
                    base_height: 64.0,
                    amplitude: 10.0,
                    wavelength: 160.0,
                    octaves: 4,
                    roughness: 0.5,
                    soil_depth: 3,
                    surface: ids[0],
                    soil: ids[1],
                    rock: ids[2],
                },
                high: Some(HighGround {
                    from: 90.0,
                    surface: ids[0],
                    soil: ids[1],
                }),
            })
            .collect();
        let biomes = hive_worldgen::Biomes::new(biomes);
        let trees = (0..256)
            .map(|i| Tree {
                name: long(i),
                trunk: ids[0],
                height: [1, 64],
                crown: Some(Crown {
                    leaves: ids[1],
                    shape: CrownShape::Cone {
                        radius: 16,
                        height: 64,
                    },
                }),
                spacing: 32,
                on: ids.clone(),
                grows: (0..64).map(|b| (long(b), 1.0)).collect(),
            })
            .collect();
        let def = hive_worldgen::WorldGenDef {
            seed: 7,
            land: Land::Biomes {
                layout: BiomeLayout {
                    size: 1024.0,
                    blend: 0.12,
                    trees: 1.0,
                    sea: Some(Sea {
                        level: 62.0,
                        share: 0.4,
                        size: 3000.0,
                        coast: 160.0,
                        depth: 30.0,
                        beach_height: 2,
                        water: ids[0],
                        floor: ids[1],
                        beach: ids[2],
                    }),
                },
                trees: Trees::new(trees, &biomes),
                biomes,
            },
        };
        let (stages, uses) = most_stages();
        let def = Terrain::new(def, Some(&code_of(stages)), &uses)
            .expect("declared")
            .clamped();
        let record = super::terrain_record(&def, &registry);
        assert_eq!(record.settings.len(), 26_124 + 608);
        let mut save = Save::new();
        let id = save.terrain(record.clone());
        // A terrain is written with an edit of it.
        save.set_chunk(id, chunk(0, 0, 0), None, &registry);
        let files = save
            .take_changes()
            .into_iter()
            .map(|file| {
                let bytes = file.parts.iter().flat_map(|part| part.iter().copied());
                (file.name, bytes.collect())
            })
            .collect();
        let mut back = Save::open(files).expect("a save it wrote");
        assert_eq!(back.terrain(record), id);
    }

    /// Stages declared as `declared`, whose code does nothing.
    fn code_of(declared: Vec<StageDef>) -> WorldStages {
        struct Idle;

        impl crate::Stages for Idle {
            fn copy(&self) -> Box<dyn crate::Stages> {
                Box::new(Self)
            }

            fn start(&mut self, _: &crate::StageWorld) {}

            fn run(&mut self, _: StageId, _: &mut crate::StageChunk<'_>) {}
        }

        WorldStages::new(
            declared,
            (Box::new(Idle) as Box<dyn crate::Stages>).into(),
            4,
            &Jobs::inline(),
        )
    }

    fn stage(name: &str, version: u32, values: &[&str]) -> StageDef {
        StageDef {
            name: name.to_owned(),
            version,
            values: values.iter().map(|&value| value.to_owned()).collect(),
            ..StageDef::default()
        }
    }

    fn used(stage: u8, place: Place, values: &[f32]) -> StageUse {
        StageUse {
            stage: StageId::new(stage),
            place,
            values: values.to_vec(),
        }
    }

    /// The record of the land `world` with `uses` of the stages `declared`.
    fn record_with(
        world: &hive_worldgen::WorldGenDef,
        declared: &[StageDef],
        uses: &[StageUse],
        registry: &BlockRegistry,
    ) -> TerrainRecord {
        let terrain = Terrain::new(world.clone(), Some(&code_of(declared.to_vec())), uses)
            .expect("declared")
            .clamped();
        let mut record = super::terrain_record(&terrain, registry);
        // As the save compares them: by name.
        record.settings.sort_by(|(a, _), (b, _)| a.cmp(b));
        record
    }

    #[test]
    fn the_record_of_stages_adds_the_settings_of_each() {
        let (registry, ids) = blocks();
        let ids = engine_ids(&registry, ids);
        let land = with_trees(ids, 1.0, two_trees(ids));
        let declared = [
            stage("test:b", 3, &["size", "amount"]),
            stage("test:a", 1, &[]),
        ];
        let uses = [
            used(0, Place::AfterTrees, &[2.5, -0.0]),
            used(1, Place::BeforeTrees, &[]),
        ];
        let with = record_with(&land, &declared, &uses, &registry);
        let alone = terrain_record(&land, &registry);
        assert_eq!(
            (with.seed, with.generator),
            (alone.seed, alone.generator),
            "a stage is no part of the generator"
        );
        let added: Vec<(String, Setting)> = with
            .settings
            .iter()
            .filter(|setting| !alone.settings.contains(setting))
            .cloned()
            .collect();
        assert_eq!(with.settings.len(), alone.settings.len() + added.len());
        let number = |name: &str, value| (name.to_owned(), Setting::F32(value));
        let whole = |name: &str, value| (name.to_owned(), Setting::U32(value));
        assert_eq!(
            added,
            [
                // Runs first, though listed after the other.
                whole("stage.test:a.order", 0),
                whole("stage.test:a.place", 0),
                whole("stage.test:a.version", 1),
                whole("stage.test:b.order", 1),
                whole("stage.test:b.place", 1),
                number("stage.test:b.value.amount", 0.0),
                number("stage.test:b.value.size", 2.5),
                whole("stage.test:b.version", 3),
            ]
        );
        let Setting::F32(zero) = added[5].1 else {
            panic!("a number");
        };
        assert_eq!(zero.to_bits(), 0, "minus zero is written as zero");
    }

    #[test]
    fn a_world_without_stages_is_the_same_whatever_the_game_declares() {
        let (registry, ids) = blocks();
        let stages = code_of(vec![stage("test:a", 1, &["size"])]);
        let def = hills(ids);
        let of = |stages| {
            convert::engine_world_gen(&registry, None, stages, &def)
                .expect("declared")
                .clamped()
        };
        let (without, with) = (of(None), of(Some(&stages)));
        assert_eq!(without, with);
        assert_eq!(
            super::terrain_record(&with, &registry),
            terrain_record(&engine_def(&registry, &def), &registry)
        );
    }

    #[test]
    fn the_record_of_stages_changes_with_what_changes_the_blocks_alone() {
        let (registry, ids) = blocks();
        let ids = engine_ids(&registry, ids);
        let land = with_trees(ids, 1.0, two_trees(ids));
        let (before, after) = (Place::BeforeTrees, Place::AfterTrees);
        let declared = [stage("test:a", 1, &["size"]), stage("test:b", 1, &["size"])];
        let uses = [used(0, after, &[1.0]), used(1, after, &[1.0])];
        let base = record_with(&land, &declared, &uses, &registry);

        let differs: [(&str, [StageDef; 2], &[StageUse]); 7] = [
            (
                "the name",
                [stage("test:c", 1, &["size"]), declared[1].clone()],
                &uses,
            ),
            (
                "the version",
                [stage("test:a", 2, &["size"]), declared[1].clone()],
                &uses,
            ),
            (
                "the name of a value",
                [stage("test:a", 1, &["amount"]), declared[1].clone()],
                &uses,
            ),
            (
                "a value",
                declared.clone(),
                &[used(0, after, &[1.5]), used(1, after, &[1.0])],
            ),
            (
                "the place",
                declared.clone(),
                &[used(0, before, &[1.0]), used(1, after, &[1.0])],
            ),
            (
                "the order",
                declared.clone(),
                &[used(1, after, &[1.0]), used(0, after, &[1.0])],
            ),
            ("the list", declared.clone(), &uses[..1]),
        ];
        for (what, declared, uses) in &differs {
            assert_ne!(
                record_with(&land, declared, uses, &registry),
                base,
                "{what}"
            );
        }

        // The side of a map and the limit of the ground, for which the version
        // speaks.
        let mut mapped = declared.clone();
        mapped[0].map = Some(16);
        mapped[1].ground = Some(6);
        assert_eq!(record_with(&land, &mapped, &uses, &registry), base);
        // The order of declaration, and so the ids.
        let [a, b] = declared.clone();
        let swapped = [used(1, after, &[1.0]), used(0, after, &[1.0])];
        assert_eq!(record_with(&land, &[b, a], &swapped, &registry), base);
        // Where the stages of different places stand in the list.
        let mixed = [used(0, after, &[1.0]), used(1, before, &[1.0])];
        let sorted = [used(1, before, &[1.0]), used(0, after, &[1.0])];
        assert_eq!(
            record_with(&land, &declared, &mixed, &registry),
            record_with(&land, &declared, &sorted, &registry)
        );
        // The place where there are no trees.
        let treeless = two_biomes(ids);
        let placed = [used(0, before, &[1.0]), used(1, before, &[1.0])];
        assert_eq!(
            record_with(&treeless, &declared, &placed, &registry),
            record_with(&treeless, &declared, &uses, &registry)
        );
    }

    #[test]
    fn an_empty_land_has_a_record_without_settings_that_comes_back() {
        let mut f = Fixture::new();
        let [grass, _, stone] = f.ids;
        let empty = WorldGenDef {
            seed: 1,
            land: crate::Land::Empty,
            stages: Vec::new(),
        };
        let registry = f.world.inner().registry().clone();
        assert_eq!(
            terrain_record(&engine_def(&registry, &empty), &registry),
            TerrainRecord {
                generator: GENERATOR_VERSION,
                seed: 1,
                settings: Vec::new(),
            }
        );
        // Its edits are apart from those of hills of the same seed, and in the
        // save.
        let edit = block_of(0, 0, 0);
        let area = around(0, 0, 0, 1);
        let load = |f: &mut Fixture, def: &WorldGenDef| {
            f.tick(|world| world.stream(def, &area)).expect("valid");
            f.world.finish_loading();
        };
        load(&mut f, &empty);
        assert_eq!(f.world.block(edit), BlockId::AIR);
        f.world.set_block(edit, grass).unwrap();
        load(&mut f, &solid(stone));
        assert_eq!(f.world.block(edit), stone);
        let mut again = reopened(&mut f);
        load(&mut again, &empty);
        assert_eq!(again.world.block(edit), grass);
        assert_eq!(again.world.block(block_of(1, 0, 0)), BlockId::AIR);
    }

    #[test]
    fn edits_of_another_generator_are_reported_for_their_terrain_only() {
        let mut f = Fixture::new();
        let [_, dirt, stone] = f.ids;
        let mut save = Save::new();
        let registry = f.world.inner().registry().clone();
        let record = terrain_record(&engine_def(&registry, &solid(stone)), &registry);
        let old = save.terrain(TerrainRecord {
            generator: GENERATOR_VERSION + 1,
            ..record
        });
        // An edit that dug the whole chunk out.
        save.set_chunk(old, chunk(0, 0, 0), None, &registry);
        f.world.open_save(save);
        assert_eq!(f.world.other_generator(), None, "no stream yet");

        f.load(stone, around(0, 0, 0, 1));
        assert_eq!(f.world.other_generator(), Some(GENERATOR_VERSION + 1));
        // A terrain with no edits from before is this generator's.
        f.load(dirt, around(0, 0, 0, 1));
        assert_eq!(f.world.other_generator(), None);
    }

    #[test]
    fn a_stale_chunk_stays_until_replaced_and_leaves_beyond_the_loaded_shell() {
        let mut f = Fixture::new();
        let [_, dirt, stone] = f.ids;
        f.load(stone, around(0, 0, 0, 2));
        // New definition, one chunk over, and no job run.
        f.stream(dirt, around(1, 0, 0, 2));
        assert_eq!(f.world.block(block_of(0, 0, 0)), stone);
        // (-3, 0, 0) is 4 from the centre: inside radius + 2, but stale, and
        // nothing would replace it.
        assert!(!f.world.is_loaded(block_of(-3, 0, 0)));
        assert!(f.world.is_loaded(block_of(-2, 0, 0)));
    }

    #[test]
    fn edits_of_a_stale_chunk_stay_with_its_terrain() {
        let mut f = Fixture::new();
        let [grass, dirt, stone] = f.ids;
        let area = around(0, 0, 0, 2);
        f.load(stone, area);
        let edge = block_of(-3, 0, 0);
        f.world.set_block(edge, grass).unwrap();
        // One chunk over: (-3, 0, 0) is stale and beyond radius + 1.
        f.stream(dirt, around(1, 0, 0, 2));
        assert!(!f.world.is_loaded(edge));

        f.load(dirt, area);
        assert_eq!(f.world.block(edge), dirt);
        f.load(stone, area);
        assert_eq!(f.world.block(edge), grass);
    }

    #[test]
    fn a_new_revision_every_tick_still_changes_the_centre() {
        let mut f = Fixture::new();
        let ids = f.ids;
        let centre = block_of(0, 0, 0);
        let mut seen = Vec::new();
        for tick in 0..200 {
            // Three definitions in turn, so that a job every 7 ticks does not
            // always see the same one.
            f.stream(ids[tick % 3], around(0, 0, 0, 0));
            // One job a tick: with 7 in flight, a job takes about 7 ticks.
            f.jobs.run_one();
            let block = f.world.block(centre);
            if seen.last() != Some(&block) {
                seen.push(block);
            }
        }
        // Air until it first arrives, then one definition after the other.
        assert!(seen.len() > 3, "{seen:?}");
    }

    #[test]
    fn a_radius_above_16_and_unknown_blocks_are_refused_and_the_stream_stays() {
        let mut f = Fixture::new();
        let stone = f.ids[2];
        f.load(stone, around(0, 0, 0, 1));
        let mut ask = |def: WorldGenDef, radius| f.world.stream(&def, &around(5, 5, 5, radius));
        for radius in [17, u32::MAX] {
            assert_eq!(
                ask(solid(stone), radius),
                Err(StreamError::RadiusTooLarge),
                "{radius}"
            );
        }
        let foreign = foreign_block();
        for field in 0..3 {
            let mut def = solid(stone);
            let terrain = hills_of(&mut def);
            *[&mut terrain.surface, &mut terrain.soil, &mut terrain.rock][field] = foreign;
            assert_eq!(ask(def, 1), Err(StreamError::UnknownBlock(foreign)));
        }
        f.tick(|_| ());
        assert_eq!(f.loaded(), ball([0, 0, 0], 2));
        assert_eq!(f.world.stream(&solid(stone), &around(0, 0, 0, 16)), Ok(()));
    }

    #[test]
    fn biomes_without_any_declared_are_refused_and_the_stream_stays() {
        let mut f = Fixture::new();
        let stone = f.ids[2];
        f.load(stone, around(0, 0, 0, 1));
        let biomes = WorldGenDef {
            seed: 1,
            land: crate::Land::Biomes(crate::BiomeLayout {
                size: 1024.0,
                blend: 0.12,
                trees: 1.0,
                sea: None,
            }),
            stages: Vec::new(),
        };
        assert_eq!(
            f.world.stream(&biomes, &around(5, 5, 5, 1)),
            Err(StreamError::NoBiomes)
        );
        f.tick(|_| ());
        assert_eq!(f.loaded(), ball([0, 0, 0], 2));
        assert_eq!(f.world.block(block_of(0, 0, 0)), stone);
    }

    /// A fixture whose game declared one biome of its rock, and the
    /// definition of that land, with `sea` if any.
    fn biome_fixture() -> (Fixture, impl Fn(Option<crate::SeaDef>) -> WorldGenDef) {
        let mut f = Fixture::new();
        let stone = f.ids[2];
        let biome = crate::BiomeDef {
            name: "t:plains".to_owned(),
            color: crate::Color::default(),
            climate: crate::Climate {
                temperature: 0.5,
                humidity: 0.5,
            },
            // Flat ground around y = 0.
            land: TerrainDef {
                amplitude: 0.0,
                base_height: 0.0,
                ..*hills_of(&mut solid(stone))
            },
            high: None,
        };
        f.world = f.world.with_biomes(&[biome], &[]);
        let def = |sea| WorldGenDef {
            seed: 1,
            land: crate::Land::Biomes(crate::BiomeLayout {
                size: 1024.0,
                blend: 0.12,
                trees: 1.0,
                sea,
            }),
            stages: Vec::new(),
        };
        (f, def)
    }

    /// A sea over the ground of [`biome_fixture`] wherever it is at.
    fn deep_sea([water, floor, beach]: [BlockId; 3]) -> crate::SeaDef {
        crate::SeaDef {
            // Above the flat ground, so every column of land is a lake too.
            level: 5.0,
            share: 0.5,
            size: 64.0,
            coast: 16.0,
            depth: 6.0,
            beach_height: 1,
            water,
            floor,
            beach,
        }
    }

    #[test]
    fn a_sea_of_an_unknown_block_is_refused_and_the_stream_stays() {
        let (mut f, def) = biome_fixture();
        let [grass, dirt, stone] = f.ids;
        f.load(stone, around(0, 0, 0, 1));
        let good = deep_sea([grass, dirt, stone]);
        let foreign = foreign_block();
        let other = BlockId::new(u16::MAX);
        let mut ask = |sea| f.world.stream(&def(Some(sea)), &around(5, 5, 5, 1));
        for share in [0.5, 0.0, f32::NAN] {
            for field in 0..3 {
                let mut sea = crate::SeaDef { share, ..good };
                *[&mut sea.water, &mut sea.floor, &mut sea.beach][field] = foreign;
                assert_eq!(ask(sea), Err(StreamError::UnknownBlock(foreign)));
            }
        }
        // The first of water, floor and beach is the one named.
        let two = crate::SeaDef {
            floor: foreign,
            beach: other,
            ..good
        };
        assert_eq!(ask(two), Err(StreamError::UnknownBlock(foreign)));
        let two = crate::SeaDef {
            water: other,
            floor: foreign,
            ..good
        };
        assert_eq!(ask(two), Err(StreamError::UnknownBlock(other)));
        f.tick(|_| ());
        assert_eq!(f.loaded(), ball([0, 0, 0], 2));

        // A game without biomes is told that first.
        let mut bare = Fixture::new();
        assert_eq!(
            bare.world.stream(&def(Some(two)), &around(0, 0, 0, 1)),
            Err(StreamError::NoBiomes)
        );

        // Air is a block every game has.
        let air = crate::SeaDef {
            water: BlockId::AIR,
            floor: BlockId::AIR,
            beach: BlockId::AIR,
            ..good
        };
        assert_eq!(f.world.stream(&def(Some(air)), &around(0, 0, 0, 1)), Ok(()));
    }

    #[test]
    fn edits_made_without_a_sea_come_back_when_it_is_taken_away() {
        let (mut f, def) = biome_fixture();
        let [grass, dirt, stone] = f.ids;
        let area = around(0, 0, 0, 1);
        let load = |f: &mut Fixture, def: WorldGenDef| {
            f.tick(|world| world.stream(&def, &area)).expect("valid");
            f.world.finish_loading();
        };
        let edit = WorldPos::new(0, 3, 0);
        let sea = deep_sea([grass, dirt, stone]);
        load(&mut f, def(None));
        assert_eq!(f.world.block(edit), BlockId::AIR);
        f.world.set_block(edit, dirt).unwrap();

        load(&mut f, def(Some(sea)));
        assert_eq!(f.world.block(edit), grass, "the sea's water");

        // A share of 0 is no sea: the very same terrain, with the edit.
        load(&mut f, def(Some(crate::SeaDef { share: 0.0, ..sea })));
        assert_eq!(f.world.block(edit), dirt);
        load(&mut f, def(Some(sea)));
        load(&mut f, def(None));
        assert_eq!(f.world.block(edit), dirt);
    }

    /// What the walk relies on: every chunk before the cursor is loaded with
    /// the request's terrain or being generated.
    fn assert_walked(f: &Fixture) {
        let streaming = f.world.streaming();
        let request = streaming.request.as_ref().expect("streaming");
        for &offset in &request.offsets[..request.cursor] {
            let pos = offset_from(request.center, offset).expect("in range");
            let loaded = streaming.loaded.get(&pos);
            assert!(
                loaded.is_some_and(|loaded| loaded.terrain == request.terrain)
                    || streaming.generating.contains(&pos),
                "{pos:?} around {:?}",
                request.center
            );
        }
    }

    /// Numbers below a bound, the same every run.
    fn seeded() -> impl FnMut(u64) -> u64 {
        // A xorshift: no dependency. The shifts are Marsaglia's 13, 7, 17 and
        // the seed any number but 0.
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        move |below| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state % below
        }
    }

    /// The requests of a game that wanders: steps, diagonals, jumps, returns,
    /// new radii and definitions, several requests in one tick at times.
    struct Wander<R> {
        random: R,
        rocks: [BlockId; 3],
        centre: [i64; 3],
        radius: u32,
        rock: BlockId,
        before: Vec<[i64; 3]>,
    }

    impl<R: FnMut(u64) -> u64> Wander<R> {
        fn new(random: R, rocks: [BlockId; 3]) -> Self {
            Self {
                random,
                rocks,
                centre: [0; 3],
                radius: 3,
                rock: rocks[0],
                before: Vec::new(),
            }
        }

        /// The requests of one tick, the last one in force afterwards.
        fn requests(&mut self) -> Vec<(WorldGenDef, StreamArea)> {
            let random = &mut self.random;
            let requests = 1 + random(8) / 6;
            let mut asked = Vec::new();
            for _ in 0..requests {
                match random(12) {
                    // A step along one axis.
                    0..=3 => self.centre[random(3) as usize] += 1 - 2 * random(2) as i64,
                    // A diagonal.
                    4..=5 => self.centre = self.centre.map(|c| c + random(3) as i64 - 1),
                    6 => self.centre = self.centre.map(|c| c + random(41) as i64 - 20),
                    // Back to an earlier centre.
                    7 if !self.before.is_empty() => {
                        self.centre = self.before[random(self.before.len() as u64) as usize];
                    }
                    8 => self.radius = random(5) as u32,
                    9 => self.rock = self.rocks[random(3) as usize],
                    // The same request again.
                    _ => {}
                }
                self.before.push(self.centre);
                let [x, y, z] = self.centre;
                asked.push((solid(self.rock), around(x, y, z, self.radius)));
            }
            asked
        }

        /// Runs some of the jobs, often not all of them.
        fn run_some(&mut self, jobs: &Jobs) {
            for _ in 0..(self.random)(150) {
                jobs.run_one();
            }
        }
    }

    #[test]
    fn every_chunk_is_loaded_after_any_moves() {
        let mut f = Fixture::new();
        let mut wander = Wander::new(seeded(), f.ids);
        for round in 0..300 {
            let asked = wander.requests();
            f.tick(|world| {
                for (def, area) in &asked {
                    world.stream(def, area).expect("valid");
                }
            });
            assert_walked(&f);
            wander.run_some(&f.jobs);
            if round % 7 != 0 {
                continue;
            }
            let (centre, radius, rock) = (wander.centre, wander.radius, wander.rock);
            f.world.finish_loading();
            assert_walked(&f);
            let streaming = f.world.streaming();
            assert!(streaming.generating.is_empty());
            let request = streaming.request.as_ref().expect("streaming");
            for pos in ball(centre, i64::from(radius) + 1) {
                let loaded = streaming.loaded.get(&pos).expect("loaded");
                assert_eq!(loaded.terrain, request.terrain, "{pos:?}");
                let block = f.world.block(api_pos(pos.origin()));
                assert_eq!(block, rock, "{pos:?} at round {round}");
            }
        }
    }

    /// The loaded chunks that are to be unloaded under the request.
    fn too_far(streaming: &Streaming) -> BTreeSet<ChunkPos> {
        let request = streaming.request.as_ref().expect("streaming");
        let loaded = streaming.loaded.iter();
        loaded
            .filter(|&(&pos, loaded)| request.leaves(pos, loaded))
            .map(|(&pos, _)| pos)
            .collect()
    }

    /// The queue holds no chunk twice, only loaded ones, and every chunk that
    /// is to be unloaded.
    fn assert_queue(f: &Fixture) {
        let streaming = f.world.streaming();
        let queued: BTreeSet<ChunkPos> = streaming.leaving.iter().copied().collect();
        assert_eq!(queued.len(), streaming.leaving.len(), "one twice");
        assert_eq!(queued, streaming.queued);
        assert!(queued.iter().all(|pos| streaming.loaded.contains_key(pos)));
        assert!(too_far(streaming).is_subset(&queued));
    }

    /// One tick that asks for `asked`: the chunks that left in it. Checks that
    /// they are as many as the rule gives.
    fn tick_and_take(f: &mut Fixture, asked: &[(WorldGenDef, StreamArea)]) -> Vec<ChunkPos> {
        let (mut loaded, mut waiting, mut far) = Default::default();
        f.tick(|world| {
            for (def, area) in asked {
                world.stream(def, area).expect("valid");
            }
            // As `update` finds them: after the tick's arrivals and requests.
            let streaming = world.streaming();
            loaded = streaming.loaded.keys().copied().collect::<BTreeSet<_>>();
            waiting = streaming.queued.clone();
            far = too_far(streaming);
        });
        let after = &f.world.streaming().loaded;
        let left: Vec<ChunkPos> = loaded
            .iter()
            .copied()
            .filter(|pos| !after.contains_key(pos))
            .collect();
        let share = 64.max(waiting.union(&far).count() / 8);
        assert_eq!(left.len(), far.len().min(share));
        assert!(left.iter().all(|pos| far.contains(pos)));
        assert_queue(f);
        left
    }

    #[test]
    fn a_tick_unloads_its_share_and_after_enough_of_them_only_the_near_stay() {
        let mut f = Fixture::new();
        let mut wander = Wander::new(seeded(), f.ids);
        let mut shared = false;
        for round in 0..300 {
            let asked = wander.requests();
            tick_and_take(&mut f, &asked);
            shared |= !too_far(f.world.streaming()).is_empty();
            wander.run_some(&f.jobs);
            if round % 7 != 0 {
                continue;
            }
            let last = asked.last().expect("one request at least").clone();
            loop {
                f.jobs.run_pending(Duration::MAX);
                tick_and_take(&mut f, std::slice::from_ref(&last));
                let streaming = f.world.streaming();
                if streaming.waiting() == 0 && streaming.generating.is_empty() {
                    break;
                }
            }
            assert!(too_far(f.world.streaming()).is_empty());
            let reach = i64::from(wander.radius);
            let loaded = f.loaded();
            let within = ball(wander.centre, reach + 2);
            assert!(loaded.iter().all(|pos| within.contains(pos)), "{round}");
            let near = ball(wander.centre, reach + 1);
            assert!(near.iter().all(|pos| loaded.contains(pos)), "{round}");
        }
        assert!(shared, "no tick left a chunk waiting");
    }

    /// A chunk that waits to leave once the centre has jumped from around the
    /// origin, at radius 4, and ticked once: the farthest of those loaded in x.
    const WAITS: [i64; 3] = [5, 0, 0];

    #[test]
    fn a_chunk_the_centre_comes_back_to_stays_loaded_with_its_edit_and_no_job() {
        let mut f = Fixture::new();
        let [grass, _, stone] = f.ids;
        let area = around(0, 0, 0, 4);
        f.load(stone, area);
        let [x, y, z] = WAITS;
        let (pos, edit) = (chunk(x, y, z), block_of(x, y, z));
        f.world.set_block(edit, grass).expect("loaded");

        f.stream(stone, around(100, 0, 0, 4));
        assert!(f.world.streaming().queued.contains(&pos));
        assert!(!f.world.streaming().loaded.contains_key(&chunk(0, 0, 0)));
        assert!(f.world.is_loaded(edit));
        let generated = f.world.chunks_generated();

        f.stream(stone, area);
        assert_eq!(f.world.block(edit), grass);
        assert!(!f.world.streaming().generating.contains(&pos));
        f.world.finish_loading();
        assert_eq!(f.world.block(edit), grass);
        // Only what had left was made again.
        let again = f.world.chunks_generated() - generated;
        assert!(again < ball([0, 0, 0], 5).len() as u64, "{again}");
    }

    #[test]
    fn a_chunk_that_waits_to_leave_is_written_and_saved() {
        let mut f = Fixture::new();
        let [grass, _, stone] = f.ids;
        f.load(stone, around(0, 0, 0, 4));
        let [x, y, z] = WAITS;
        let (pos, edit) = (chunk(x, y, z), block_of(x, y, z));
        f.stream(stone, around(100, 0, 0, 4));
        assert!(f.world.streaming().queued.contains(&pos));
        f.world.set_block(edit, grass).expect("loaded");
        assert!(f.world.streaming().unsaved.contains(&pos));

        while f.world.streaming().waiting() > 0 {
            f.tick(|_| ());
        }
        assert!(!f.world.is_loaded(edit));
        assert!(f.world.streaming().unsaved.is_empty());
        let terrain = f.world.streaming().terrain().expect("streaming");
        assert!(f.world.save().chunk(terrain, pos).is_some());
        f.load(stone, around(0, 0, 0, 4));
        assert_eq!(f.world.block(edit), grass);
    }

    #[test]
    fn stale_chunks_beyond_the_radius_and_one_leave_in_shares() {
        let mut f = Fixture::new();
        let [_, dirt, stone] = f.ids;
        f.load(stone, around(0, 0, 0, 4));
        // New definition and no job run: everything loaded is stale.
        let asked = [(solid(dirt), around(1, 0, 0, 4))];
        assert_eq!(tick_and_take(&mut f, &asked).len(), 64);
        while f.world.streaming().waiting() > 0 {
            tick_and_take(&mut f, &asked);
        }
        let stayed: Vec<ChunkPos> = ball([0, 0, 0], 5)
            .into_iter()
            .filter(|pos| ball([1, 0, 0], 5).contains(pos))
            .collect();
        assert_eq!(f.loaded(), stayed);
    }

    #[test]
    fn finishing_the_load_leaves_no_chunk_waiting() {
        let mut f = Fixture::new();
        let stone = f.ids[2];
        f.load(stone, around(0, 0, 0, 4));
        f.stream(stone, around(100, 0, 0, 4));
        assert!(f.world.streaming().waiting() > 0);
        f.world.finish_loading();
        assert_eq!(f.world.streaming().waiting(), 0);
        assert_eq!(f.loaded(), ball([100, 0, 0], 5));
    }

    #[test]
    fn a_jump_empties_in_the_ticks_the_rule_gives() {
        let mut f = Fixture::new();
        let stone = f.ids[2];
        f.load(stone, around(0, 0, 0, 8));
        // Enough that an eighth of them is the share at first.
        let mut waiting = f.loaded().len();
        assert!(waiting / 8 > 64);
        f.stream(stone, around(100, 0, 0, 8));
        loop {
            waiting -= 64.max(waiting / 8).min(waiting);
            assert_eq!(f.world.streaming().waiting(), waiting);
            assert_eq!(f.loaded().len(), waiting, "no job has run");
            if waiting == 0 {
                break;
            }
            f.tick(|_| ());
        }
    }

    #[test]
    fn a_centre_that_moves_every_tick_unloads_the_first_queued_first() {
        let mut f = Fixture::new();
        let stone = f.ids[2];
        f.load(stone, around(0, 0, 0, 6));
        // The tick each waiting chunk was queued in.
        let mut since = BTreeMap::new();
        let mut oldest = 0;
        for tick in 1..=60 {
            let before: Vec<ChunkPos> = f.world.streaming().leaving.iter().copied().collect();
            f.jobs.run_pending(Duration::MAX);
            tick_and_take(&mut f, &[(solid(stone), around(tick, 0, 0, 6))]);
            let after: Vec<ChunkPos> = f.world.streaming().leaving.iter().copied().collect();
            // What stayed of the old queue is its end, now at the front.
            let stayed = before.iter().filter(|pos| after.contains(pos)).count();
            assert_eq!(after[..stayed], before[before.len() - stayed..]);
            since.retain(|pos, _| after.contains(pos));
            for pos in after {
                let queued = *since.entry(pos).or_insert(tick);
                oldest = oldest.max(tick - queued);
            }
        }
        // Something waited, and none for long: the queue settles where an
        // eighth of it is what a step brings, some 200 chunks.
        assert!(oldest > 0 && oldest < 20, "{oldest}");
    }

    #[test]
    fn a_definition_that_changes_every_tick_queues_no_chunk_twice() {
        let mut f = Fixture::new();
        let rocks = f.ids;
        f.load(rocks[0], around(0, 0, 0, 4));
        let mut most = 0;
        for tick in 1..=40 {
            // Out and back, so that waiting chunks come into reach again.
            let x = [0, 3, 6, 3][tick % 4];
            let asked = [(solid(rocks[tick % 3]), around(x, 0, 0, 4))];
            f.jobs.run_pending(Duration::MAX);
            tick_and_take(&mut f, &asked);
            let streaming = f.world.streaming();
            assert!(streaming.waiting() <= streaming.loaded.len());
            most = most.max(streaming.waiting());
        }
        assert!(most > 0);
    }

    #[test]
    fn the_same_moves_unload_the_same_chunks_on_the_same_ticks() {
        let run = || {
            let mut f = Fixture::new();
            let mut wander = Wander::new(seeded(), f.ids);
            (0..100)
                .map(|_| {
                    let asked = wander.requests();
                    let left = tick_and_take(&mut f, &asked);
                    wander.run_some(&f.jobs);
                    left
                })
                .collect::<Vec<_>>()
        };
        let first = run();
        assert!(first.iter().any(|left| !left.is_empty()));
        assert_eq!(first, run());
    }

    #[test]
    fn a_step_walks_only_the_chunks_that_came_into_reach() {
        let mut f = Fixture::new();
        let stone = f.ids[2];
        let def = solid(stone);
        // Only the request, with no tick to walk it.
        let left = |f: &mut Fixture, x| {
            f.world.stream(&def, &around(x, 0, 0, 12)).expect("valid");
            let request = f.world.streaming().request.as_ref().expect("streaming");
            (request.cursor, request.offsets.len())
        };
        // A cursor at 0 stays there: nothing is known to be walked.
        assert_eq!(left(&mut f, 0).0, 0);
        assert_eq!(left(&mut f, 1).0, 0);

        f.world.finish_loading();
        let request = f.world.streaming().request.as_ref().expect("streaming");
        assert_eq!(request.cursor, request.offsets.len(), "walked to the end");
        let (cursor, all) = left(&mut f, 2);
        assert!(cursor > 0 && (all - cursor) * 3 < all, "{cursor} of {all}");
    }

    #[test]
    fn a_jump_across_the_world_unloads_the_old_chunks() {
        let mut f = Fixture::new();
        let stone = f.ids[2];
        let at = |x| StreamArea {
            center: WorldPos::new(x, 0, 0),
            radius: 1,
        };
        // Nearly 2^59 chunks apart, so the square of the distance passes `i64`.
        f.load(stone, at(i64::MIN));
        f.load(stone, at(i64::MAX));
        // The half of the ball of radius 2 that exists.
        let expected: Vec<ChunkPos> = ball([0, 0, 0], 2)
            .into_iter()
            .filter(|c| c.x() <= 0)
            .map(|c| chunk(ChunkPos::MAX + c.x(), c.y(), c.z()))
            .collect();
        assert_eq!(f.loaded(), expected);
        assert!(f.chunk_positions().iter().all(|p| p.x() > 0));
    }

    #[test]
    fn repeating_a_request_is_the_same_revision() {
        let mut f = Fixture::new();
        let [_, dirt, stone] = f.ids;
        // A NaN is clamped to the minimum, so it compares equal to itself.
        let mut def = solid(stone);
        hills_of(&mut def).amplitude = f32::NAN;
        f.world.stream(&def, &around(0, 0, 0, 1)).unwrap();
        f.world.stream(&def, &around(0, 0, 0, 1)).unwrap();
        let revision = |f: &Fixture| f.world.streaming().request.as_ref().unwrap().revision;
        assert_eq!(revision(&f), 1);
        // A, B, A are three.
        f.stream(dirt, around(0, 0, 0, 1));
        f.world.stream(&def, &around(0, 0, 0, 1)).unwrap();
        assert_eq!(revision(&f), 3);
    }

    #[test]
    fn the_stream_stops_at_the_edge_of_the_world() {
        let mut f = Fixture::new();
        let stone = f.ids[2];
        let area = StreamArea {
            center: WorldPos::new(i64::MAX, i64::MAX, i64::MIN),
            radius: 2,
        };
        f.load(stone, area);
        let (min, max) = (ChunkPos::MIN, ChunkPos::MAX);
        // The eighth of the ball of radius 3 that exists.
        let expected: Vec<ChunkPos> = ball([0, 0, 0], 3)
            .into_iter()
            .filter(|c| c.x() <= 0 && c.y() <= 0 && c.z() >= 0)
            .map(|c| chunk(max + c.x(), max + c.y(), min + c.z()))
            .collect();
        assert_eq!(f.loaded(), expected);
        assert!(f.world.is_loaded(area.center));
    }

    #[test]
    fn a_long_flight_holds_the_loaded_chunks_and_saves_the_edits() {
        let mut f = Fixture::new();
        let [grass, _, stone] = f.ids;
        f.load(stone, around(0, 0, 0, 2));
        f.world.set_block(block_of(0, 0, 0), grass).unwrap();
        for x in 0..40 {
            f.stream(stone, around(x, x / 3, 0, 2));
            for _ in 0..40 {
                f.jobs.run_one();
            }
        }
        f.world.finish_loading();
        let loaded = f.loaded();
        assert!(loaded.len() <= ball([0, 0, 0], 4).len());
        assert_eq!(f.chunk_positions(), loaded);
        let save = f.world.save();
        let id = f
            .world
            .streaming()
            .request
            .as_ref()
            .expect("streaming")
            .terrain;
        let saved: Vec<ChunkPos> = save.chunks(id).map(|(pos, _)| pos).collect();
        assert_eq!(saved, [chunk(0, 0, 0)]);
        let streaming = f.world.streaming();
        assert!(streaming.unsaved.is_empty());
        assert!(streaming.generating.is_empty());
    }

    /// The sandbox's terrain at its default sliders, seen from where its camera
    /// starts, but at y = 64, the middle of the ground's range: what the
    /// memory of a world is measured with (M8b). Copied, since a game is not a
    /// dependency of the engine.
    #[test]
    fn the_default_terrain_holds_at_most_1100_mixed_chunks() {
        let mut f = Fixture::new();
        let [grass, dirt, stone] = f.ids;
        let def = |amplitude| WorldGenDef {
            seed: 7,
            land: crate::Land::Hills(TerrainDef {
                base_height: 64.0,
                amplitude,
                wavelength: 160.0,
                octaves: 5,
                roughness: 0.5,
                soil_depth: 3,
                surface: grass,
                soil: dirt,
                rock: stone,
            }),
            stages: Vec::new(),
        };
        let area = StreamArea {
            center: WorldPos::new(0, 64, 200),
            radius: 12,
        };
        // The default, another terrain (flat, so that rock replaces what was
        // mixed and the other way round), and the default again.
        for amplitude in [56.0, 0.0, 56.0] {
            f.tick(|world| world.stream(&def(amplitude), &area))
                .expect("valid");
            f.world.finish_loading();
            let mixed = f.mixed();
            assert!(mixed > 0 && mixed <= 1100, "{amplitude}: {mixed}");
        }
    }

    /// The entries of `log` from `from` on.
    fn changes(log: &ChangeLog, from: u64) -> Option<Vec<ChunkPos>> {
        log.since(from).map(Iterator::collect)
    }

    /// Where the logs of what streamed and what was written end.
    fn ends(f: &Fixture) -> [u64; 2] {
        [f.world.streamed_log().end(), f.world.written_log().end()]
    }

    #[test]
    fn the_logs_say_which_chunks_arrived_left_and_were_written() {
        let mut f = Fixture::new();
        let [grass, _, stone] = f.ids;
        let area = around(0, 0, 0, 1);
        let [streamed, written] = ends(&f);
        f.stream(stone, area);
        let reset = "the first request resets both";
        assert_eq!(changes(f.world.streamed_log(), streamed), None, "{reset}");
        assert_eq!(changes(f.world.written_log(), written), None, "{reset}");
        let [streamed, written] = ends(&f);
        assert_eq!(changes(f.world.streamed_log(), streamed), Some(Vec::new()));

        f.world.finish_loading();
        let mut arrived = changes(f.world.streamed_log(), streamed).expect("kept");
        arrived.sort_unstable();
        assert_eq!(arrived, ball([0, 0, 0], 2));
        assert_eq!(changes(f.world.written_log(), written), Some(Vec::new()));

        // A batch is one entry a chunk, however its blocks are ordered.
        let [streamed, written] = ends(&f);
        let mut batch: Vec<(WorldPos, BlockId)> = (0..10_000)
            .map(|i: i64| {
                let (x, y, z) = (i % SIZE, i / (SIZE * SIZE), i / SIZE % SIZE);
                (WorldPos::new(x, y, z), grass)
            })
            .collect();
        f.world.set_blocks(&batch).expect("loaded");
        let one = Some(vec![chunk(0, 0, 0)]);
        assert_eq!(changes(f.world.written_log(), written), one);
        batch.truncate(2);
        batch.insert(1, (block_of(1, 0, 0), grass));
        let [_, written] = ends(&f);
        f.world.set_blocks(&batch).expect("loaded");
        let both = vec![chunk(0, 0, 0), chunk(1, 0, 0)];
        assert_eq!(changes(f.world.written_log(), written), Some(both));
        // A write is in the log of writes alone.
        assert_eq!(changes(f.world.streamed_log(), streamed), Some(Vec::new()));

        let [streamed, written] = ends(&f);
        f.load(stone, around(100, 0, 0, 1));
        let entries = changes(f.world.streamed_log(), streamed).expect("kept");
        for pos in ball([0, 0, 0], 2).into_iter().chain(ball([100, 0, 0], 2)) {
            assert!(entries.contains(&pos), "{pos:?}");
        }
        assert_eq!(changes(f.world.written_log(), written), Some(Vec::new()));
    }

    #[test]
    fn the_log_of_writes_keeps_its_last_8192_entries() {
        let mut f = Fixture::new();
        let stone = f.ids[2];
        f.load(stone, around(0, 0, 0, 0));
        let [_, start] = ends(&f);
        for i in 0..WRITTEN_LOG_LENGTH {
            let id = [BlockId::AIR, stone][i % 2];
            f.world.set_block(block_of(0, 0, 0), id).expect("loaded");
        }
        let written = |f: &Fixture, from| changes(f.world.written_log(), from);
        assert_eq!(written(&f, start).expect("all kept").len(), 8192);
        f.world
            .set_block(block_of(0, 0, 0), BlockId::AIR)
            .expect("loaded");
        assert_eq!(written(&f, start), None);
        assert_eq!(written(&f, start + 1).expect("kept").len(), 8192);
        let end = f.world.written_log().end();
        assert_eq!(written(&f, end), Some(Vec::new()));
        assert_eq!(written(&f, end + 1), Some(Vec::new()), "no panic");
    }

    #[test]
    fn the_log_of_streamed_chunks_keeps_its_last_32768_entries() {
        let mut log = ChangeLog::new(STREAMED_LOG_LENGTH);
        for i in 0..=32_768 {
            log.push(chunk(i, 0, 0));
        }
        assert_eq!(changes(&log, 0), None);
        let kept = changes(&log, 1).expect("kept");
        assert_eq!(kept.len(), 32_768);
        assert_eq!(kept[0], chunk(1, 0, 0));
    }

    /// Streams hills around a point that moves one chunk a tick.
    #[derive(Debug, Default)]
    struct Hills {
        blocks: Vec<BlockId>,
    }

    impl Game for Hills {
        fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
            for name in ["test:grass", "test:dirt", "test:stone"] {
                self.blocks.push(setup.block(&crate::BlockDef::new(name))?);
            }
            Ok(())
        }

        fn tick(&mut self, input: &TickInput, world: &mut World) {
            let mut def = solid(self.blocks[2]);
            hills_of(&mut def).surface = self.blocks[0];
            hills_of(&mut def).soil = self.blocks[1];
            hills_of(&mut def).base_height = 40.0;
            hills_of(&mut def).amplitude = 30.0;
            hills_of(&mut def).octaves = 3;
            let x = i64::try_from(input.tick.0.min(3)).expect("small");
            world.stream(&def, &around(x, 1, 0, 2)).expect("valid");
        }

        fn present(&self, _: &PresentInput, _: &mut Frame) {}
    }

    #[test]
    fn threads_and_inline_jobs_give_the_same_blocks() {
        let mut threaded = Runner::new(Hills::default(), TickRate::DEFAULT).unwrap();
        let mut inline =
            Runner::with_jobs(Hills::default(), TickRate::DEFAULT, Jobs::inline()).unwrap();
        for runner in [&mut threaded, &mut inline] {
            for _ in 0..5 {
                runner.step();
                runner.run_jobs(Duration::from_millis(1));
            }
            runner.finish_loading();
        }
        // Which chunks beyond radius + 1 stayed depends on when each arrived,
        // so the comparison is over the ones every run has.
        for pos in ball([3, 1, 0], 3) {
            let [a, b] = [&threaded, &inline].map(|r| {
                assert!(r.world().is_loaded(api_pos(pos.origin())), "{pos:?}");
                r.world().inner().chunk(pos)
            });
            assert_eq!(a.is_some(), b.is_some(), "{pos:?}");
            if let (Some(a), Some(b)) = (a, b) {
                assert!(a.blocks().eq(b.blocks()), "{pos:?}");
            }
        }
    }

    #[test]
    fn a_chunk_arrives_at_the_start_of_a_tick() {
        /// Records how many ticks found the origin's chunk loaded.
        #[derive(Debug, Default)]
        struct Watch {
            hills: Hills,
            loaded: Vec<bool>,
        }

        impl Game for Watch {
            fn init(&mut self, setup: &mut Setup) -> Result<(), SetupError> {
                self.hills.init(setup)
            }

            fn tick(&mut self, input: &TickInput, world: &mut World) {
                self.loaded.push(world.is_loaded(WorldPos::new(0, 32, 0)));
                self.hills.tick(input, world);
            }

            fn present(&self, _: &PresentInput, _: &mut Frame) {}
        }

        let mut runner =
            Runner::with_jobs(Watch::default(), TickRate::DEFAULT, Jobs::inline()).unwrap();
        runner.step();
        runner.step();
        assert_eq!(runner.world().chunks_generated(), 0, "no job has run");
        runner.run_jobs(Duration::MAX);
        assert_eq!(runner.world().chunks_generated(), 0, "not taken yet");
        runner.step();
        // Without a stream everywhere is loaded, as on the first tick.
        assert_eq!(runner.simulation().game().loaded, [true, false, true]);
    }

    #[test]
    fn a_generation_job_from_its_bytes_gives_what_running_it_gives() {
        for case in CASES {
            let (def, pos, ..) = case.request();
            let def = Terrain::from(def);
            let job = GenerateChunk {
                generator: Arc::new(def.generator()),
                def: def.clone(),
                pos,
            };
            let mut bytes = Vec::new();
            job.encode(&mut bytes);
            let sent = GenerateChunk::decode(&bytes);
            assert_eq!((&sent.def, sent.pos), (&def, pos), "{}", case.name);

            let made = sent.run();
            bytes.clear();
            GenerateChunk::encode_output(&made, &mut bytes);
            let blocks = made.expect("the engine's stages never fail");
            assert_eq!(hash(&blocks), case.expected, "{}", case.name);
            let back = GenerateChunk::decode_output(&bytes).expect("as it was made");
            assert!(Ok(&back) == job.run().as_ref(), "{}", case.name);
            let (in_place, ..) = case.generate();
            assert!(back == in_place, "{}", case.name);
            // A chunk of one block stays stored as one.
            assert_eq!(format!("{back:?}"), format!("{blocks:?}"), "{}", case.name);
        }
    }

    #[test]
    fn the_error_of_a_job_survives_its_bytes() {
        let failed = Err(StageError {
            stage: "test:islands".to_owned(),
            why: "é\0 and more".to_owned(),
        });
        let mut bytes = Vec::new();
        GenerateChunk::encode_output(&failed, &mut bytes);
        assert_eq!(GenerateChunk::decode_output(&bytes), failed);
    }

    #[test]
    fn decoded_jobs_of_one_definition_share_a_generator() {
        let fixture = Fixture::new();
        let registry = fixture.world.inner().registry().clone();
        let first = engine_def(&registry, &hills(fixture.ids));
        let mut second = first.clone();
        second.seed += 1;
        let pos = chunk(0, 0, 0);
        let decode = |def: &hive_worldgen::WorldGenDef| {
            let job = GenerateChunk {
                def: def.clone().into(),
                pos,
                generator: Arc::new(Generator::new(def)),
            };
            let mut bytes = Vec::new();
            job.encode(&mut bytes);
            GenerateChunk::decode(&bytes)
        };
        let generated = |def: &hive_worldgen::WorldGenDef| {
            let mut blocks = ChunkBlocks::new();
            Generator::new(def)
                .generate(pos, &mut blocks)
                .expect("the engine's stages never fail");
            blocks
        };
        assert!(generated(&first) != generated(&second), "the seeds differ");

        let mut third = second.clone();
        third.seed += 1;
        let jobs = [&first, &first, &second, &first, &third, &first, &second].map(decode);
        let shared = |a: usize, b: usize| Arc::ptr_eq(&jobs[a].generator, &jobs[b].generator);
        assert!(shared(0, 1));
        assert!(!shared(1, 2));
        // The two used last are kept: the third definition takes the place of the
        // second, and not of the first, which was used after it.
        assert!(shared(0, 3) && shared(0, 5));
        assert!(!shared(2, 6));
        for job in &jobs {
            let blocks = job.run().expect("the engine's stages never fail");
            assert!(blocks == generated(&job.def.world), "{:?}", job.def);
        }
    }

    /// Hills of three blocks across height 0, so that the chunks around the
    /// origin are mixed.
    fn hills(ids: [BlockId; 3]) -> WorldGenDef {
        let mut def = solid(ids[2]);
        hills_of(&mut def).surface = ids[0];
        hills_of(&mut def).soil = ids[1];
        hills_of(&mut def).base_height = 0.0;
        hills_of(&mut def).amplitude = 24.0;
        hills_of(&mut def).octaves = 3;
        def
    }

    /// The blocks of each of `chunks`, air where the world holds none.
    fn contents(f: &Fixture, chunks: &[ChunkPos]) -> Vec<Vec<hive_world::BlockId>> {
        let volume = usize::try_from(SIZE * SIZE * SIZE).expect("small");
        chunks
            .iter()
            .map(|&pos| match f.world.inner().chunk(pos) {
                Some(chunk) => chunk.blocks().map(|(_, id)| id).collect(),
                None => vec![hive_world::BlockId::AIR; volume],
            })
            .collect()
    }

    /// A ball of `block` over any block.
    fn ball_of(center: WorldPos, radius: u32, block: BlockId) -> Fill {
        Fill {
            shape: Shape::Ball { center, radius },
            block,
            over: Over::Any,
        }
    }

    /// A box of `block` over any block, from the first block of the chunk
    /// `first` to the last of `last`.
    fn box_of(first: [i64; 3], last: [i64; 3], block: BlockId) -> Fill {
        let corner = |[x, y, z]: [i64; 3], add| {
            WorldPos::new(x * SIZE + add, y * SIZE + add, z * SIZE + add)
        };
        Fill {
            shape: Shape::Box {
                from: corner(first, 0),
                to: corner(last, SIZE - 1),
            },
            block,
            over: Over::Any,
        }
    }

    /// Orders `fill` in a tick.
    fn give(f: &mut Fixture, fill: &Fill) {
        f.tick(|world| world.fill(fill)).expect("a valid order");
    }

    /// When an order is given, against the loading of what it reaches.
    #[derive(Clone, Copy, Debug)]
    enum When {
        Before,
        InFlight,
        HalfWay,
        After,
    }

    #[test]
    fn an_order_gives_the_same_blocks_whenever_it_is_given() {
        let ids = Fixture::new().ids;
        let [grass, dirt, stone] = ids;
        let shapes = [
            Shape::Box {
                from: WorldPos::new(-30, -20, -25),
                to: WorldPos::new(40, 20, 33),
            },
            Shape::Ball {
                center: WorldPos::new(10, 0, -5),
                radius: 35,
            },
        ];
        let rules = [
            (grass, Over::Any),
            (grass, Over::Only(vec![dirt, stone])),
            (grass, Over::Except(vec![BlockId::AIR, grass])),
            (BlockId::AIR, Over::Any),
            (stone, Over::Only(vec![BlockId::AIR])),
        ];
        let area = around(0, 0, 0, 2);
        let chunks = ball([0, 0, 0], 3);
        let run = |order: Option<&Fill>, when: When| {
            let mut f = Fixture::new();
            let stream = |f: &mut Fixture| {
                f.tick(|world| world.stream(&hills(ids), &area))
                    .expect("valid");
            };
            stream(&mut f);
            match when {
                When::Before => {}
                When::InFlight => {
                    for _ in 0..40 {
                        assert!(f.jobs.run_one());
                    }
                }
                When::HalfWay => {
                    // Too few for all that the shapes reach.
                    for _ in 0..10 {
                        assert!(f.jobs.run_one());
                    }
                    stream(&mut f);
                    let loaded = f.loaded().len();
                    assert!(loaded > 0 && loaded < chunks.len(), "{loaded}");
                }
                When::After => f.world.finish_loading(),
            }
            if let Some(order) = order {
                f.world.fill(order).expect("a valid order");
                let owed = f.world.streaming().owed.len();
                assert_eq!(owed == 0, matches!(when, When::After), "{when:?}");
            }
            f.world.finish_loading();
            assert!(f.world.streaming().owed.is_empty());
            contents(&f, &chunks)
        };
        let plain = run(None, When::After);
        for shape in shapes {
            for (block, over) in &rules {
                let order = Fill {
                    shape,
                    block: *block,
                    over: over.clone(),
                };
                let wanted = run(Some(&order), When::After);
                assert!(wanted != plain, "{order:?} changes nothing");
                for when in [When::Before, When::InFlight, When::HalfWay] {
                    assert!(run(Some(&order), when) == wanted, "{order:?} {when:?}");
                }
            }
        }
    }

    #[test]
    fn orders_apply_to_an_owed_chunk_in_the_order_given() {
        let mut f = Fixture::new();
        let [grass, dirt, stone] = f.ids;
        f.load(stone, around(0, 0, 0, 0));
        let center = block_of(20, 0, 0);
        give(&mut f, &ball_of(center, 6, grass));
        give(&mut f, &ball_of(center, 3, BlockId::AIR));
        give(&mut f, &ball_of(center, 1, dirt));
        f.load(stone, around(20, 0, 0, 0));
        let at = |dx| {
            f.world
                .block(WorldPos::new(center.x + dx, center.y, center.z))
        };
        assert_eq!(
            [at(0), at(2), at(5), at(8)],
            [dirt, BlockId::AIR, grass, stone]
        );
    }

    #[test]
    fn a_chunk_edited_and_unloaded_gets_the_order_over_its_edit() {
        let mut f = Fixture::new();
        let [grass, dirt, stone] = f.ids;
        f.load(stone, around(0, 0, 0, 0));
        let (kept, covered) = (WorldPos::new(20, 20, 20), WorldPos::new(5, 5, 5));
        f.world.set_block(kept, dirt).expect("loaded");
        f.world.set_block(covered, dirt).expect("loaded");
        f.load(stone, around(20, 0, 0, 0));
        assert!(!f.world.is_loaded(kept));
        give(&mut f, &ball_of(covered, 2, grass));
        f.load(stone, around(0, 0, 0, 0));
        assert_eq!(f.world.block(kept), dirt);
        assert_eq!(f.world.block(covered), grass);
        assert_eq!(f.world.block(WorldPos::new(9, 5, 5)), stone);
    }

    #[test]
    fn a_new_definition_leaves_what_is_owed_to_the_old_terrain() {
        let mut f = Fixture::new();
        let [grass, dirt, stone] = f.ids;
        let area = around(0, 0, 0, 1);
        let at = WorldPos::new(5, 5, 5);
        // A third terrain, whose jobs are in flight when the order is given.
        f.stream(grass, area);
        f.stream(stone, area);
        give(&mut f, &ball_of(at, 2, BlockId::AIR));
        assert_eq!(f.world.streaming().owed.len(), 1);
        // Its chunk arrives, older than the request that owes the order, and
        // the request changes again before the owed job is done.
        while f.jobs.run_one() {}
        f.stream(dirt, area);
        assert_eq!(f.world.block(at), grass);
        assert!(f.jobs.run_one(), "the owed job is the first");
        f.tick(|_| ());
        assert!(f.world.streaming().owed.is_empty());
        assert_eq!(f.world.block(at), grass, "not stored, though newer");

        f.world.finish_loading();
        assert_eq!(f.world.block(at), dirt);
        assert!(f.world.streaming().unsaved.is_empty());
        f.load(stone, area);
        assert_eq!(f.world.block(at), BlockId::AIR);
        assert_eq!(f.world.block(WorldPos::new(9, 5, 5)), stone);
    }

    #[test]
    fn a_new_definition_empties_the_old_generator_s_columns() {
        let mut f = Fixture::new();
        let [grass, _, stone] = f.ids;
        let area = around(0, 0, 0, 1);
        f.tick(|world| world.stream(&steep(stone), &area))
            .expect("valid");
        f.world.finish_loading();
        let generator = |f: &Fixture| {
            let request = f.world.streaming().request.as_ref().expect("streaming");
            Arc::clone(&request.generator)
        };
        let old = generator(&f);
        let kept = old.kept_columns();
        assert!(kept > 0);

        // Moving keeps the generator, and what it kept.
        f.tick(|world| world.stream(&steep(stone), &around(1, 0, 0, 1)))
            .expect("valid");
        assert!(Arc::ptr_eq(&old, &generator(&f)));
        assert_eq!(old.kept_columns(), kept);

        f.tick(|world| world.stream(&steep(grass), &area))
            .expect("valid");
        assert!(!Arc::ptr_eq(&old, &generator(&f)));
        assert_eq!(old.kept_columns(), 0);
    }

    #[test]
    fn an_unchanged_owed_chunk_of_an_old_terrain_is_not_stored() {
        let mut f = Fixture::new();
        let [grass, dirt, stone] = f.ids;
        f.load(stone, around(0, 0, 0, 0));
        // Within one chunk, ball and all.
        let at = WorldPos::new(20 * SIZE + 5, 5, 5);
        // It spares all there is in the chunk, and the request changes before
        // the owed job is submitted, with nothing loaded where it goes.
        let spares = Fill {
            over: Over::Only(vec![grass]),
            ..ball_of(at, 2, BlockId::AIR)
        };
        f.tick(|world| {
            world.fill(&spares).expect("a valid order");
            world.stream(&solid(dirt), &around(20, 0, 0, 0))
        })
        .expect("valid");
        assert!(f.jobs.run_one(), "the owed job is the first");
        f.tick(|_| ());
        assert!(f.world.streaming().owed.is_empty());
        assert!(!f.world.is_loaded(at), "a chunk of the old terrain");

        // So an order given now is owed in the terrain asked for.
        give(&mut f, &ball_of(at, 2, grass));
        f.world.finish_loading();
        assert_eq!(f.world.block(at), grass);
        assert_eq!(f.world.block(WorldPos::new(at.x + 8, at.y, at.z)), dirt);
    }

    #[test]
    fn wanted_chunks_arrive_while_far_more_are_owed() {
        let mut f = Fixture::new();
        let [grass, _, stone] = f.ids;
        f.load(stone, around(0, 0, 0, 0));
        // 257 blocks a side from a chunk's first one: 9 chunks an axis.
        let from = WorldPos::new(1000 * SIZE, 0, 0);
        let to = WorldPos::new(from.x + 256, 256, 256);
        let shape = Shape::Box { from, to };
        let order = Fill {
            shape,
            ..box_of([0, 0, 0], [0, 0, 0], grass)
        };
        give(&mut f, &order);
        assert_eq!(f.world.streaming().owed.len(), 729);
        assert_eq!(f.world.waiting(), 729);
        assert_eq!(f.world.generating(), MAX_OWED_GENERATING);

        f.stream(stone, around(100, 0, 0, 2));
        assert_eq!(
            f.world.streaming().owed_generating.len(),
            MAX_OWED_GENERATING
        );
        assert!(f.world.generating() > MAX_OWED_GENERATING);
        while f.jobs.run_one() {}
        for _ in 0..12 {
            f.tick(|_| ());
            assert!(f.world.streaming().owed_generating.len() <= MAX_OWED_GENERATING);
        }
        for pos in ball([100, 0, 0], 2) {
            assert!(f.world.is_loaded(api_pos(pos.origin())), "{pos:?}");
        }
        assert!(f.world.streaming().owed.len() > 500);
    }

    #[test]
    fn a_tick_takes_16_owed_results() {
        let mut f = Fixture::new();
        let [grass, _, stone] = f.ids;
        f.load(stone, around(0, 0, 0, 0));
        give(&mut f, &box_of([10, 0, 0], [14, 1, 3], grass));
        assert_eq!(f.world.streaming().owed.len(), 40);
        while f.jobs.run_one() {}
        f.tick(|_| ());
        assert_eq!(f.world.streaming().owed.len(), 24);
    }

    #[test]
    fn an_order_kept_over_a_reload_that_adds_blocks_is_applied() {
        let mut f = Fixture::new();
        let [grass, _, stone] = f.ids;
        f.load(stone, around(0, 0, 0, 0));
        let at = block_of(20, 0, 0);
        let order = Fill {
            over: Over::Except(vec![BlockId::AIR]),
            ..ball_of(at, 2, grass)
        };
        give(&mut f, &order);

        let mut builder = RegistryBuilder::new();
        for name in ["test:grass", "test:dirt", "test:stone", "test:new"] {
            let properties = BlockProperties {
                color: [0.5; 3],
                opaque: true,
                textures: None,
            };
            builder.register(name, properties).expect("a new name");
        }
        f.world.reload(builder.build(), 0, &[], &[]);
        f.load(stone, around(20, 0, 0, 0));
        assert_eq!(f.world.block(at), grass);
    }

    /// The terrain the stream asks for.
    fn requested(f: &Fixture) -> TerrainId {
        f.world.streaming().terrain().expect("streaming")
    }

    #[test]
    fn an_order_out_of_reach_goes_into_the_save_and_loads_nothing() {
        let mut f = Fixture::new();
        let [grass, _, stone] = f.ids;
        f.load(stone, around(0, 0, 0, 1));
        let (loaded, streamed) = (f.loaded(), f.world.streamed_log().end());
        // One that changes nothing is as if never given.
        give(
            &mut f,
            &Fill {
                over: Over::Only(vec![grass]),
                ..box_of([20, 0, 0], [21, 0, 0], grass)
            },
        );
        give(&mut f, &box_of([30, 0, 0], [31, 0, 0], grass));
        f.world.finish_orders();
        assert!(f.world.streaming().owed.is_empty());
        let saved: Vec<ChunkPos> = f
            .world
            .save()
            .chunks(requested(&f))
            .map(|(pos, _)| pos)
            .collect();
        assert_eq!(saved, [chunk(30, 0, 0), chunk(31, 0, 0)]);
        assert_eq!(f.loaded(), loaded);
        assert_eq!(f.chunk_positions(), loaded);
        assert_eq!(f.world.streamed_log().end(), streamed);
    }

    /// The files of `f`'s world, opened into a new one.
    fn reopened(f: &mut Fixture) -> Fixture {
        let files = f
            .world
            .save_changes(Vec::new(), Vec::new())
            .into_iter()
            .map(|file| (file.name, file.parts.concat()))
            .collect();
        let mut reopened = Fixture::new();
        reopened
            .world
            .open_save(Save::open(files).expect("its own files"));
        reopened
    }

    #[test]
    fn a_save_holds_what_is_done_and_after_finish_orders_all() {
        let [grass, _, stone] = Fixture::new().ids;
        let order = box_of([20, 0, 0], [21, 0, 0], grass);
        let [first, second] = [20, 21].map(|x| block_of(x, 0, 0));
        for finish in [false, true] {
            let mut f = Fixture::new();
            f.load(stone, around(0, 0, 0, 0));
            give(&mut f, &order);
            assert!(f.jobs.run_one());
            f.tick(|_| ());
            assert_eq!(f.world.streaming().owed.len(), 1);
            if finish {
                f.world.finish_orders();
            }
            let mut again = reopened(&mut f);
            again.load(stone, around(20, 0, 0, 0));
            assert_eq!(again.world.block(first), grass);
            let wanted = if finish { grass } else { stone };
            assert_eq!(again.world.block(second), wanted, "{finish}");
        }
    }

    #[test]
    fn no_loaded_chunk_is_owed_an_order_in_its_terrain() {
        let mut f = Fixture::new();
        let [grass, dirt, stone] = f.ids;
        // A fixed xorshift64, so that the moves and orders are the same each
        // run.
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = move |below: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            i64::try_from(seed % below).expect("small")
        };
        let (mut center, mut rock) = (0, stone);
        let mut most = 0;
        for step in 0..400 {
            if next(4) == 0 {
                center = next(7) - 3;
            }
            if next(10) == 0 {
                rock = [grass, dirt, stone][usize::try_from(next(3)).expect("small")];
            }
            f.stream(rock, around(center, 0, 0, 1));
            if next(3) == 0 {
                let at = block_of(next(13) - 6, next(3) - 1, next(3) - 1);
                let block = [BlockId::AIR, grass][usize::try_from(next(2)).expect("small")];
                let radius = u32::try_from(next(50)).expect("small");
                f.world.fill(&ball_of(at, radius, block)).expect("valid");
            }
            for _ in 0..next(30) {
                f.jobs.run_one();
            }
            let streaming = f.world.streaming();
            for (&pos, loaded) in &streaming.loaded {
                let owed = streaming.owed.contains_key(&(loaded.terrain, pos));
                assert!(!owed, "step {step}: {pos:?}");
            }
            most = most.max(streaming.owed.len());
        }
        assert!(most > 0);
        f.world.finish_orders();
        assert!(f.world.streaming().owed.is_empty());
    }
}
