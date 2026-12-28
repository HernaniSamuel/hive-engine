//! One chunk as a `CHUNK` record: a palette into its region's block names, then
//! runs of equal blocks. See the crate docs for the layout.

use std::sync::Arc;

use hive_world::{BlockId, BlockRegistry, CHUNK_SIZE, ChunkBlocks, LocalPos};

use crate::format::{self, Reader, Reason};

/// Blocks in a chunk, and so what the runs of a record add up to.
const VOLUME: usize = (CHUNK_SIZE as usize).pow(3);

/// Chunks along each edge of a region (ADR 0030).
pub(crate) const REGION_SIZE: i64 = 16;
/// Chunks in a region: the indices of its records are below it.
pub(crate) const REGION_VOLUME: u16 = 4096;

/// A block's position in the file's order, x fastest, then z, then y.
fn block_index(local: LocalPos) -> usize {
    let side = CHUNK_SIZE as usize;
    usize::from(local.x()) + side * (usize::from(local.z()) + side * usize::from(local.y()))
}

/// The position at `index` in the file's order, which must be below
/// [`VOLUME`].
fn local_at(index: usize) -> LocalPos {
    let side = CHUNK_SIZE as usize;
    let part = |shift: usize| (index / shift % side) as u8;
    LocalPos::new(part(1), part(side * side), part(side)).expect("each part is below the side")
}

/// A chunk as the save holds it: its record and the names the record's palette
/// points into. Cheap to clone, and can be decoded on any thread.
#[derive(Clone)]
pub struct EncodedChunk {
    /// The whole record, header included.
    record: Arc<[u8]>,
    /// The region's names, as they were when this was taken. They only grow,
    /// so they explain every record made before.
    names: Arc<Vec<String>>,
}

impl EncodedChunk {
    pub(crate) fn new(record: Arc<[u8]>, names: Arc<Vec<String>>) -> Self {
        Self { record, names }
    }

    /// The blocks, with the ids of `registry`, stored as one if they are all
    /// equal.
    ///
    /// # Panics
    ///
    /// If `registry` lacks a block the chunk names. A registry that holds every
    /// name of [`Save::block_names`](crate::Save::block_names), and those the
    /// chunks were saved with, cannot.
    pub fn decode(&self, registry: &BlockRegistry) -> ChunkBlocks {
        let mut runs = Vec::new();
        let (_, palette) = parse(
            &self.record[format::RECORD_HEADER..],
            self.names.len(),
            |entry, length| runs.push((entry, length)),
        )
        .expect("a record was checked when the save opened, or made by it");
        let ids: Vec<BlockId> = palette
            .iter()
            .map(|&name| {
                let name = &self.names[usize::from(name)];
                let id = registry.id(name);
                assert!(id.is_some(), "block {name:?} is not in the registry");
                id.unwrap_or(BlockId::AIR)
            })
            .collect();

        // Filling with the block of the longest run leaves the fewest writes.
        let mut blocks = ChunkBlocks::new();
        let base = runs
            .iter()
            .max_by_key(|&&(_, length)| length)
            .map_or(BlockId::AIR, |&(entry, _)| ids[entry]);
        blocks.fill(base);
        let mut start = 0;
        for (entry, length) in runs {
            let id = ids[entry];
            if id != base {
                for index in start..start + length {
                    blocks.set(local_at(index), id);
                }
            }
            start += length;
        }
        blocks.compact();
        blocks
    }
}

/// Reads the payload of a `CHUNK` record, gives each run to `run` as its place
/// in the palette and its length, and returns the index in the region and the
/// palette, as indices into the names.
///
/// Everything is checked: the palette against `name_count` and the runs against
/// the chunk's size.
pub(crate) fn parse(
    payload: &[u8],
    name_count: usize,
    mut run: impl FnMut(usize, usize),
) -> Result<(u16, Vec<u16>), Reason> {
    let mut reader = Reader::new(payload);
    let index = reader.u16()?;
    if index >= REGION_VOLUME {
        return Err("a chunk's index is outside its region");
    }
    let count = usize::from(reader.u16()?);
    // Checked before allocating.
    if count * 2 > reader.len() {
        return Err("a palette is longer than its record");
    }
    let mut palette = Vec::with_capacity(count);
    for _ in 0..count {
        let name = reader.u16()?;
        if usize::from(name) >= name_count {
            return Err("a palette names no block");
        }
        palette.push(name);
    }
    let mut total = 0;
    while !reader.is_empty() {
        let entry = reader.varint()? as usize;
        let length = reader.varint()? as usize;
        if entry >= palette.len() {
            return Err("a run is outside the palette");
        }
        if length == 0 || length > VOLUME - total {
            return Err("a run's length is out of range");
        }
        total += length;
        run(entry, length);
    }
    if total != VOLUME {
        return Err("the runs do not fill the chunk");
    }
    Ok((index, palette))
}

/// The record of `chunk` (air for `None`) at `index` of a region, adding to
/// `names` any block it lacks.
///
/// # Panics
///
/// If the chunk holds a block that `registry` did not give, or the region comes
/// to name more than 65 535 blocks.
pub(crate) fn encode(
    index: u16,
    chunk: Option<&ChunkBlocks>,
    names: &mut Arc<Vec<String>>,
    registry: &BlockRegistry,
) -> Arc<[u8]> {
    // The distinct blocks, in order of first appearance, and the runs as
    // (palette entry, length).
    let mut palette: Vec<BlockId> = Vec::new();
    let mut runs: Vec<(u16, u32)> = Vec::new();
    if let Some(chunk) = chunk.filter(|chunk| chunk.uniform().is_none()) {
        let mut ids = vec![BlockId::AIR; VOLUME];
        for (local, id) in chunk.blocks() {
            ids[block_index(local)] = id;
        }
        // The palette entry of each block id, plus 1; 0 for none yet.
        let mut entries = vec![0u16; registry.len()];
        for run in ids.chunk_by(|a, b| a == b) {
            let id = run[0];
            let slot = entries
                .get_mut(id.index())
                .expect("a chunk's blocks are in its registry");
            if *slot == 0 {
                palette.push(id);
                // At most 32 768 distinct blocks in a chunk.
                *slot = palette.len() as u16;
            }
            runs.push((*slot - 1, run.len() as u32));
        }
    } else {
        palette.push(chunk.and_then(ChunkBlocks::uniform).unwrap_or(BlockId::AIR));
        runs.push((0, VOLUME as u32));
    }

    let palette: Vec<u16> = palette
        .into_iter()
        .map(|id| {
            let name = registry
                .name(id)
                .expect("a chunk's blocks are in its registry");
            let at = names.iter().position(|n| n == name).unwrap_or_else(|| {
                Arc::make_mut(names).push(name.to_owned());
                names.len() - 1
            });
            u16::try_from(at).expect("a region names at most 65535 blocks")
        })
        .collect();

    let mut out = Vec::new();
    format::record(&mut out, format::TAG_CHUNK, |out| {
        out.extend_from_slice(&index.to_le_bytes());
        format::count(out, palette.len(), "a palette of at most 32768 blocks");
        for name in &palette {
            out.extend_from_slice(&name.to_le_bytes());
        }
        for &(entry, length) in &runs {
            format::varint(out, u32::from(entry));
            format::varint(out, length);
        }
    });
    out.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_order_is_x_then_z_then_y() {
        for (index, (x, y, z)) in [
            (0, (0, 0, 0)),
            (1, (1, 0, 0)),
            (32, (0, 0, 1)),
            (1024, (0, 1, 0)),
            (32_767, (31, 31, 31)),
        ] {
            let local = LocalPos::new(x, y, z).unwrap();
            assert_eq!(local_at(index), local);
            assert_eq!(block_index(local), index);
        }
    }
}
