//! [`Save`], a world's edits and state in memory, and the files it writes.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

use hive_world::{BlockRegistry, ChunkBlocks, ChunkPos, is_valid_name};

use crate::chunk::{self, EncodedChunk, REGION_SIZE};
use crate::format;
use crate::terrain::{TerrainId, TerrainRecord};

/// A file of a save: its name and its content.
#[derive(Debug, Clone)]
pub struct SaveFile {
    /// `world.hive` or `region.<terrain>.<x>.<y>.<z>.hive`.
    pub name: String,
    /// The content: the parts in order. They are shared with the [`Save`], so
    /// taking a file copies no chunk.
    pub parts: Vec<Arc<[u8]>>,
}

/// The name of the file of the parameters and the game's state.
pub(crate) const WORLD_FILE: &str = "world.hive";

/// Where a region is: its terrain, then x, y and z in regions.
pub(crate) type RegionKey = (TerrainId, [i64; 3]);

/// The name of the file of a region.
pub(crate) fn region_file((terrain, [x, y, z]): RegionKey) -> String {
    format!("region.{}.{x}.{y}.{z}.hive", terrain.0)
}

/// The region that holds a chunk and the chunk's index in it.
fn locate(pos: ChunkPos) -> ([i64; 3], u16) {
    let region = [pos.x(), pos.y(), pos.z()].map(|c| c.div_euclid(REGION_SIZE));
    let [x, y, z] = [pos.x(), pos.y(), pos.z()].map(|c| c.rem_euclid(REGION_SIZE) as u16);
    (region, x + 16 * z + 256 * y)
}

/// The position of the chunk at `index` of a region whose coordinates are in
/// range.
fn position(region: [i64; 3], index: u16) -> ChunkPos {
    let [x, z, y] = [index % 16, index / 16 % 16, index / 256].map(i64::from);
    let [rx, ry, rz] = region;
    ChunkPos::new(
        rx * REGION_SIZE + x,
        ry * REGION_SIZE + y,
        rz * REGION_SIZE + z,
    )
    .expect("a region in range holds only chunks in range")
}

/// The edited chunks of one region.
#[derive(Default)]
pub(crate) struct Region {
    /// The names the records' palettes point into. It only grows.
    pub(crate) names: Arc<Vec<String>>,
    /// Whole `CHUNK` records, by index.
    pub(crate) chunks: BTreeMap<u16, Arc<[u8]>>,
    /// Whether it differs from what was last given out, or opened.
    pub(crate) changed: bool,
}

/// The engine's parameters and the game's own state, the content of
/// `world.hive`.
pub(crate) struct State {
    pub(crate) game: Vec<u8>,
    /// Sorted by name.
    pub(crate) params: Vec<(String, f32)>,
}

/// A world's edits, the engine's parameters and the game's state, in memory and
/// encoded (ADRs 0030 and 0031). Nothing here reads or writes: files go in
/// through [`Save::open`] and come out through [`Save::take_changes`].
#[derive(Default)]
pub struct Save {
    /// `None` until there is a `world.hive`.
    pub(crate) state: Option<State>,
    pub(crate) state_changed: bool,
    /// Settings sorted by name. No entry for [`TerrainId::WRITTEN`].
    pub(crate) terrains: BTreeMap<TerrainId, TerrainRecord>,
    pub(crate) regions: BTreeMap<RegionKey, Region>,
}

impl Save {
    /// An empty save.
    pub fn new() -> Self {
        Self::default()
    }

    /// Every block name the saved chunks may use, `hive:air` included if one
    /// does. A region keeps a name after its last use, so there may be more
    /// names than blocks in the chunks. Blocks named only by a terrain's
    /// settings are not here: no chunk is made of them.
    pub fn block_names(&self) -> BTreeSet<&str> {
        self.regions
            .values()
            .flat_map(|region| region.names.iter().map(String::as_str))
            .collect()
    }

    /// The id of the terrain with the seed and settings of `record`: the one
    /// the save already has, or a new one, above every other and never
    /// [`TerrainId::WRITTEN`]. The generator version is not compared, and the
    /// one the terrain had first is kept.
    ///
    /// Settings are compared by name, so a terrain with a setting the other
    /// lacks is another terrain.
    ///
    /// A terrain is written to files only with its chunks.
    ///
    /// # Panics
    ///
    /// If two settings have one name, or a block setting holds a name that is
    /// not a block's. Names and numbers of settings above 65 535 bytes or
    /// entries panic when a file is made.
    pub fn terrain(&mut self, record: TerrainRecord) -> TerrainId {
        let record = record.normalized();
        let found = self
            .terrains
            .iter()
            .find(|(_, other)| other.same_terrain(&record));
        if let Some((&id, _)) = found {
            return id;
        }
        let highest = self.terrains.keys().next_back().map_or(0, |id| id.0);
        // Only a file made by hand can hold the last id; then the lowest free
        // one serves.
        let id = highest.checked_add(1).unwrap_or_else(|| {
            (1..=u32::MAX)
                .find(|&n| !self.terrains.contains_key(&TerrainId(n)))
                .expect("fewer than 2^32 terrains fit in memory")
        });
        self.terrains.insert(TerrainId(id), record);
        TerrainId(id)
    }

    /// The generator version of a terrain: `None` for
    /// [`TerrainId::WRITTEN`] and an id this save did not give.
    pub fn generator(&self, id: TerrainId) -> Option<u32> {
        self.terrains.get(&id).map(|record| record.generator)
    }

    /// Keeps the blocks of a chunk as an edit of the terrain `id`; `None` is a
    /// chunk of air, which is an edit like any other. It costs about 20 µs for
    /// a surface chunk, and marks the file as changed only if the chunk's bytes
    /// differ.
    ///
    /// # Panics
    ///
    /// If `id` is not [`TerrainId::WRITTEN`] or of this save, or the chunk
    /// holds a block that `registry` did not give. A region that comes to name
    /// more than 65 535 blocks panics too.
    pub fn set_chunk(
        &mut self,
        id: TerrainId,
        pos: ChunkPos,
        chunk: Option<&ChunkBlocks>,
        registry: &BlockRegistry,
    ) {
        assert!(
            id == TerrainId::WRITTEN || self.terrains.contains_key(&id),
            "{id:?} is not a terrain of this save"
        );
        let (at, index) = locate(pos);
        let region = self.regions.entry((id, at)).or_default();
        let record = chunk::encode(index, chunk, &mut region.names, registry);
        if region.chunks.get(&index) != Some(&record) {
            region.chunks.insert(index, record);
            region.changed = true;
        }
    }

    /// The edit of the chunk at `pos` in the terrain `id`, if there is one.
    pub fn chunk(&self, id: TerrainId, pos: ChunkPos) -> Option<EncodedChunk> {
        let (at, index) = locate(pos);
        let region = self.regions.get(&(id, at))?;
        let record = region.chunks.get(&index)?;
        Some(EncodedChunk::new(record.clone(), region.names.clone()))
    }

    /// Every edited chunk of the terrain `id`, in an order that depends only on
    /// the positions.
    pub fn chunks(&self, id: TerrainId) -> impl Iterator<Item = (ChunkPos, EncodedChunk)> + '_ {
        self.regions
            .range((id, [i64::MIN; 3])..=(id, [i64::MAX; 3]))
            .flat_map(|(&(_, at), region)| {
                region.chunks.iter().map(move |(&index, record)| {
                    let encoded = EncodedChunk::new(record.clone(), region.names.clone());
                    (position(at, index), encoded)
                })
            })
    }

    /// Replaces the game's bytes and the parameters, and marks `world.hive` as
    /// changed if they differ (values by their bits). The first call always
    /// does, so a new save gets its `world.hive`.
    ///
    /// # Panics
    ///
    /// If a parameter's name is not `namespace:name` or is repeated.
    pub fn set_state(&mut self, game: Vec<u8>, mut params: Vec<(String, f32)>) {
        params.sort_by(|a, b| a.0.cmp(&b.0));
        assert!(
            params.windows(2).all(|pair| pair[0].0 < pair[1].0),
            "a parameter is repeated"
        );
        for (name, _) in &params {
            assert!(is_valid_name(name), "invalid parameter name {name:?}");
        }
        let same = self.state.as_ref().is_some_and(|state| {
            state.game == game
                && state.params.len() == params.len()
                && state
                    .params
                    .iter()
                    .zip(&params)
                    .all(|((a, x), (b, y))| a == b && x.to_bits() == y.to_bits())
        });
        if !same {
            self.state = Some(State { game, params });
            self.state_changed = true;
        }
    }

    /// The game's bytes and the parameters in name order, both empty if the
    /// save has no `world.hive`.
    pub fn state(&self) -> (&[u8], &[(String, f32)]) {
        self.state
            .as_ref()
            .map_or((&[], &[]), |state| (&state.game, &state.params))
    }

    /// The files that changed since the last call (or since the save was
    /// opened), whole, `world.hive` last. They should be stored in this order,
    /// and kept until they are.
    ///
    /// # Panics
    ///
    /// If a length of the format is exceeded: a string above 65 535 bytes, more
    /// than 65 535 parameters, or a game state of 4 GiB.
    pub fn take_changes(&mut self) -> Vec<SaveFile> {
        let mut files = Vec::new();
        for (&key, region) in &mut self.regions {
            if std::mem::take(&mut region.changed) {
                files.push(region_content(key, region, self.terrains.get(&key.0)));
            }
        }
        if std::mem::take(&mut self.state_changed)
            && let Some(state) = &self.state
        {
            files.push(world_content(state));
        }
        files
    }
}

impl fmt::Debug for Save {
    // Not the chunks: there can be thousands.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Save")
            .field("terrains", &self.terrains.len())
            .field("regions", &self.regions.len())
            .finish_non_exhaustive()
    }
}

/// The `END` record that closes a file of `records` records before it.
fn end_record(out: &mut Vec<u8>, records: usize) {
    let records = u32::try_from(records).expect("a file has fewer than 2^32 records");
    format::record(out, format::TAG_END, |out| {
        out.extend_from_slice(&records.to_le_bytes());
    });
}

fn region_content(key: RegionKey, region: &Region, terrain: Option<&TerrainRecord>) -> SaveFile {
    let (id, at) = key;
    let mut head = Vec::new();
    format::header(&mut head, format::KIND_REGION);
    format::record(&mut head, format::TAG_REGION, |out| {
        out.extend_from_slice(&id.0.to_le_bytes());
        for c in at {
            out.extend_from_slice(&c.to_le_bytes());
        }
    });
    if let Some(terrain) = terrain {
        format::record(&mut head, format::TAG_TERRAIN, |out| terrain.write(out));
    }
    format::record(&mut head, format::TAG_NAMES, |out| {
        format::count(
            out,
            region.names.len(),
            "a region names at most 65535 blocks",
        );
        for name in region.names.iter() {
            format::string(out, name);
        }
    });
    let mut end = Vec::new();
    // REGION and NAMES, TERRAIN if there is one, and the chunks.
    end_record(
        &mut end,
        2 + usize::from(terrain.is_some()) + region.chunks.len(),
    );

    let mut parts: Vec<Arc<[u8]>> = Vec::with_capacity(region.chunks.len() + 2);
    parts.push(head.into());
    parts.extend(region.chunks.values().cloned());
    parts.push(end.into());
    SaveFile {
        name: region_file(key),
        parts,
    }
}

fn world_content(state: &State) -> SaveFile {
    let mut out = Vec::new();
    format::header(&mut out, format::KIND_WORLD);
    format::record(&mut out, format::TAG_STATE, |out| {
        out.extend_from_slice(&state.game);
    });
    for (name, value) in &state.params {
        format::record(&mut out, format::TAG_PARAM, |out| {
            format::string(out, name);
            out.extend_from_slice(&value.to_le_bytes());
        });
    }
    end_record(&mut out, 1 + state.params.len());
    SaveFile {
        name: WORLD_FILE.to_owned(),
        parts: vec![out.into()],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regions_floor_and_index_x_then_z_then_y() {
        for (chunk, region, index) in [
            ((0, 0, 0), [0, 0, 0], 0),
            ((1, 2, 3), [0, 0, 0], 1 + 16 * 3 + 256 * 2),
            ((-1, -16, -17), [-1, -1, -2], 15 + 16 * 15),
            (
                (ChunkPos::MIN, ChunkPos::MAX, ChunkPos::MIN),
                [ChunkPos::MIN / 16, ChunkPos::MAX / 16, ChunkPos::MIN / 16],
                256 * 15,
            ),
        ] {
            let (x, y, z) = chunk;
            let pos = ChunkPos::new(x, y, z).unwrap();
            assert_eq!(locate(pos), (region, index), "{chunk:?}");
            assert_eq!(position(region, index), pos);
        }
    }

    /// What a save read from files writes again must be what it read: nothing
    /// is lost, not the order of names nor a terrain's generator.
    #[test]
    fn the_committed_save_is_written_again_byte_for_byte() {
        let committed: [(&str, &[u8]); 3] = [
            ("world.hive", include_bytes!("../tests/saves/v1/world.hive")),
            (
                "region.0.0.0.0.hive",
                include_bytes!("../tests/saves/v1/region.0.0.0.0.hive"),
            ),
            (
                "region.1.-1.0.0.hive",
                include_bytes!("../tests/saves/v1/region.1.-1.0.0.hive"),
            ),
        ];
        let files = committed
            .map(|(name, bytes)| (name.to_owned(), bytes.to_vec()))
            .to_vec();
        let mut save = Save::open(files).unwrap();
        assert!(save.take_changes().is_empty());
        save.state_changed = true;
        for region in save.regions.values_mut() {
            region.changed = true;
        }
        let written = save.take_changes();
        assert_eq!(written.len(), committed.len());
        assert_eq!(written.last().unwrap().name, WORLD_FILE);
        for (name, bytes) in committed {
            let file = written.iter().find(|f| f.name == name).unwrap();
            assert_eq!(file.parts.concat(), bytes, "{name}");
        }
    }
}
