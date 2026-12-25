//! Reading a save's files, checking everything, so that nothing after
//! [`Save::open`] can fail on their content.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use hive_world::{ChunkPos, is_valid_name};

use crate::chunk::{self, REGION_SIZE};
use crate::error::SaveError;
use crate::format::{self, Reader, Reason};
use crate::save::{Region, RegionKey, Save, State, WORLD_FILE, region_file};
use crate::terrain::{TerrainId, TerrainRecord, is_block_name};

/// A record of a file.
struct Record<'a> {
    tag: u8,
    payload: &'a [u8],
    /// Header and payload, as in the file.
    whole: &'a [u8],
}

/// Why one file was refused.
enum Fault {
    Damaged(Reason),
    TooNew(u16),
}

impl From<Reason> for Fault {
    fn from(reason: Reason) -> Self {
        Self::Damaged(reason)
    }
}

/// The records of a file without its header and `END`, each with its checksum
/// verified.
fn records(mut reader: Reader<'_>) -> Result<Vec<Record<'_>>, Reason> {
    let mut records = Vec::new();
    loop {
        let start = reader;
        let tag = reader.u8()?;
        let len = reader.u32()? as usize;
        let crc = reader.u32()?;
        let payload = reader.take(len)?;
        if format::crc32(tag, payload) != crc {
            return Err("a checksum is wrong");
        }
        if tag == format::TAG_END {
            let mut payload = Reader::new(payload);
            let count = payload.u32()? as usize;
            payload.end()?;
            if count != records.len() {
                return Err("records are missing or extra");
            }
            return if reader.is_empty() {
                Ok(records)
            } else {
                Err("bytes after the end")
            };
        }
        // `take` above succeeded, so this cannot fail.
        let mut again = start;
        let whole = again.take(format::RECORD_HEADER + len)?;
        records.push(Record {
            tag,
            payload,
            whole,
        });
    }
}

/// Why a record is not the one expected where it is.
fn misplaced(tag: u8) -> Reason {
    match tag {
        format::TAG_STATE
        | format::TAG_PARAM
        | format::TAG_REGION
        | format::TAG_NAMES
        | format::TAG_CHUNK
        | format::TAG_TERRAIN => "records out of order",
        _ => "an unknown kind of record",
    }
}

/// The next record, which must have `tag`.
fn expect<'a>(
    records: &mut impl Iterator<Item = Record<'a>>,
    tag: u8,
    missing: Reason,
) -> Result<Record<'a>, Reason> {
    let record = records.next().ok_or(missing)?;
    if record.tag == tag {
        Ok(record)
    } else {
        Err(misplaced(record.tag))
    }
}

fn world(records: Vec<Record<'_>>) -> Result<State, Reason> {
    let mut records = records.into_iter();
    let game = expect(&mut records, format::TAG_STATE, "no game state")?
        .payload
        .to_vec();
    let mut params: Vec<(String, f32)> = Vec::new();
    for record in records {
        if record.tag != format::TAG_PARAM {
            return Err(misplaced(record.tag));
        }
        let mut reader = Reader::new(record.payload);
        let name = reader.string()?;
        if !is_valid_name(name) {
            return Err("an invalid parameter name");
        }
        if let Some((last, _)) = params.last() {
            if name == last {
                return Err("a parameter is repeated");
            }
            if name < last.as_str() {
                return Err("parameters out of order");
            }
        }
        let value = reader.f32()?;
        reader.end()?;
        params.push((name.to_owned(), value));
    }
    Ok(State { game, params })
}

/// Whether every chunk of a region at `c` on one axis is a chunk that exists.
/// `ChunkPos::MIN` and one past `MAX` are multiples of 16.
fn region_in_range(c: i64) -> bool {
    (ChunkPos::MIN / REGION_SIZE..=ChunkPos::MAX / REGION_SIZE).contains(&c)
}

fn region(records: Vec<Record<'_>>) -> Result<(RegionKey, Option<TerrainRecord>, Region), Reason> {
    let mut records = records.into_iter();

    let head = expect(&mut records, format::TAG_REGION, "no region record")?;
    let mut reader = Reader::new(head.payload);
    let id = TerrainId(reader.u32()?);
    let at = [reader.i64()?, reader.i64()?, reader.i64()?];
    reader.end()?;
    if !at.into_iter().all(region_in_range) {
        return Err("a region is outside the world");
    }

    let terrain = if id == TerrainId::WRITTEN {
        None
    } else {
        let record = expect(&mut records, format::TAG_TERRAIN, "no terrain record")?;
        Some(TerrainRecord::read(record.payload)?)
    };

    let record = expect(&mut records, format::TAG_NAMES, "no block names")?;
    let mut reader = Reader::new(record.payload);
    let count = reader.u16()?;
    let mut names: Vec<String> = Vec::new();
    // A set finds repeats without comparing every pair.
    let mut seen = BTreeSet::new();
    for _ in 0..count {
        let name = reader.string()?;
        if !is_block_name(name) {
            return Err("an invalid block name");
        }
        if !seen.insert(name) {
            return Err("a block name is repeated");
        }
        names.push(name.to_owned());
    }
    reader.end()?;

    let mut chunks = BTreeMap::new();
    for record in records {
        if record.tag != format::TAG_CHUNK {
            return Err(misplaced(record.tag));
        }
        let (index, _) = chunk::parse(record.payload, names.len(), |_, _| {})?;
        if let Some((&last, _)) = chunks.last_key_value() {
            if index == last {
                return Err("a chunk is repeated");
            }
            if index < last {
                return Err("chunks out of order");
            }
        }
        chunks.insert(index, Arc::from(record.whole));
    }

    let region = Region {
        names: Arc::new(names),
        chunks,
        changed: false,
    };
    Ok(((id, at), terrain, region))
}

/// Reads one file into `save`.
fn file(save: &mut Save, name: &str, bytes: &[u8]) -> Result<(), Fault> {
    let mut reader = Reader::new(bytes);
    if reader.take(format::MAGIC.len())? != format::MAGIC {
        return Err("not a save file".into());
    }
    let kind = reader.u8()?;
    let version = reader.u16()?;
    if version > format::VERSION {
        return Err(Fault::TooNew(version));
    }
    if version != format::VERSION {
        return Err("an unknown format version".into());
    }
    match kind {
        format::KIND_WORLD => {
            if name != WORLD_FILE {
                return Err("the name does not fit the content".into());
            }
            let state = world(records(reader)?)?;
            if save.state.replace(state).is_some() {
                return Err("a file is repeated".into());
            }
        }
        format::KIND_REGION => {
            let (key, terrain, region) = region(records(reader)?)?;
            if name != region_file(key) {
                return Err("the name does not fit the content".into());
            }
            if let Some(terrain) = terrain {
                let known = save
                    .terrains
                    .entry(key.0)
                    .or_insert_with(|| terrain.clone());
                if known.generator != terrain.generator || !known.same_terrain(&terrain) {
                    return Err("two terrains have one id".into());
                }
            }
            if save.regions.insert(key, region).is_some() {
                return Err("a file is repeated".into());
            }
        }
        _ => return Err("an unknown kind of file".into()),
    }
    Ok(())
}

impl Save {
    /// The save held by `files`, as names and contents. No files give an empty
    /// save, and any subset of a save's files gives the chunks of those it
    /// has, with an empty state if `world.hive` is not one of them.
    ///
    /// Files are read in name order, so the error for a bad save does not
    /// depend on the order they were listed in.
    ///
    /// # Errors
    ///
    /// [`SaveError::TooNew`] for a file of a newer format version;
    /// [`SaveError::Damaged`] for one that is not a save file or does not hold
    /// together, and for regions of one terrain that disagree about it.
    pub fn open(mut files: Vec<(String, Vec<u8>)>) -> Result<Self, SaveError> {
        files.sort_by(|a, b| a.0.cmp(&b.0));
        let mut save = Self::new();
        for (name, bytes) in files {
            file(&mut save, &name, &bytes).map_err(|fault| match fault {
                Fault::Damaged(reason) => SaveError::Damaged {
                    file: name.clone(),
                    reason: reason.to_owned(),
                },
                Fault::TooNew(version) => SaveError::TooNew {
                    file: name.clone(),
                    version,
                },
            })?;
        }
        Ok(save)
    }
}
