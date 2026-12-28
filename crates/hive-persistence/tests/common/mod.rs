//! What the tests share: a registry, chunks, the committed save's content, and
//! a second writer of the format, written from the table in the crate docs, to
//! build files that the crate's own writer never would.

// Each test binary uses a part of this, and nothing outside it sees it.
#![allow(dead_code, unreachable_pub)]
// Clippy exempts `unwrap` only inside `#[test]` functions.
#![allow(clippy::unwrap_used)]

use hive_persistence::{Save, SaveFile, Setting, TerrainRecord};
use hive_world::{
    BlockProperties, BlockRegistry, Chunk, ChunkBlocks, ChunkPos, LocalPos, RegistryBuilder, World,
};

/// A registry with the given blocks after `hive:air`, in order.
pub fn registry(names: &[&str]) -> BlockRegistry {
    let mut builder = RegistryBuilder::new();
    for name in names {
        builder
            .register(
                name,
                BlockProperties {
                    color: [0.5; 3],
                    opaque: true,
                    textures: None,
                },
            )
            .unwrap();
    }
    builder.build()
}

pub const BLOCKS: [&str; 3] = ["game:stone", "game:dirt", "game:grass"];

pub fn pos(x: i64, y: i64, z: i64) -> ChunkPos {
    ChunkPos::new(x, y, z).unwrap()
}

pub fn local(x: u8, y: u8, z: u8) -> LocalPos {
    LocalPos::new(x, y, z).unwrap()
}

/// A chunk of a world of `registry`, holding the block `block(x, y, z)` names
/// at each place.
pub fn chunk(registry: &BlockRegistry, block: impl Fn(u8, u8, u8) -> &'static str) -> Chunk {
    let mut blocks = ChunkBlocks::new();
    for y in 0..32 {
        for z in 0..32 {
            for x in 0..32 {
                blocks.set(local(x, y, z), registry.id(block(x, y, z)).unwrap());
            }
        }
    }
    blocks.compact();
    chunk_of(registry, &blocks)
}

/// A chunk holding `blocks`, which must not be all air: a world makes no chunk
/// for air.
pub fn chunk_of(registry: &BlockRegistry, blocks: &ChunkBlocks) -> Chunk {
    let mut world = World::new(registry.clone());
    let at = pos(0, 0, 0);
    world.replace_chunk(at, blocks).unwrap();
    world.chunk(at).unwrap().clone()
}

/// The blocks of `chunk`, as the names `registry` gives them.
pub fn names_of(registry: &BlockRegistry, blocks: &ChunkBlocks) -> Vec<String> {
    blocks
        .blocks()
        .map(|(_, id)| registry.name(id).unwrap().to_owned())
        .collect()
}

pub fn blocks_of(chunk: &Chunk) -> ChunkBlocks {
    let mut blocks = ChunkBlocks::new();
    for (at, id) in chunk.blocks() {
        blocks.set(at, id);
    }
    blocks
}

/// Air over a slab of stone, with dirt and grass on it: a few runs.
pub fn slab(x: u8, y: u8, z: u8) -> &'static str {
    match y {
        0..=3 => "game:stone",
        4 => "game:dirt",
        5 if (x + z).is_multiple_of(7) => "game:grass",
        _ => "hive:air",
    }
}

/// The record of the committed save's terrain.
pub fn record() -> TerrainRecord {
    TerrainRecord {
        generator: 1,
        seed: 0x0123_4567_89AB_CDEF,
        settings: vec![
            (
                "terrain.rock".to_owned(),
                Setting::Block("game:stone".to_owned()),
            ),
            ("terrain.amplitude".to_owned(), Setting::F32(24.5)),
            ("terrain.octaves".to_owned(), Setting::U32(4)),
        ],
    }
}

/// The game's bytes and parameters of the committed save.
pub const GAME: &[u8] = b"a game's own bytes\x00\xff";
pub const PARAMS: [(&str, f32); 2] = [("game:gravity", -9.5), ("game:speed", 2.5)];

/// The content of `tests/saves/v1/`, built through the public API.
pub fn version_1() -> Save {
    let registry = registry(&BLOCKS);
    let mut save = Save::new();
    let written = hive_persistence::TerrainId::WRITTEN;
    save.set_chunk(
        written,
        pos(1, 2, 3),
        Some(chunk(&registry, slab).content()),
        &registry,
    );
    let terrain = save.terrain(record());
    let odd = chunk(&registry, |x, y, z| {
        if (x, y, z) == (31, 31, 31) {
            "game:grass"
        } else {
            "game:dirt"
        }
    });
    save.set_chunk(terrain, pos(-3, 1, 2), Some(odd.content()), &registry);
    // A chunk dug to air.
    save.set_chunk(terrain, pos(-1, 0, 0), None, &registry);
    let params = PARAMS
        .iter()
        .map(|&(name, value)| (name.to_owned(), value))
        .collect();
    save.set_state(GAME.to_vec(), params);
    save
}

/// The files of `changes`, as `Save::open` takes them.
pub fn files(changes: &[SaveFile]) -> Vec<(String, Vec<u8>)> {
    changes
        .iter()
        .map(|file| (file.name.clone(), file.parts.concat()))
        .collect()
}

/// A second writer of the format, from the crate docs.
pub mod hand {
    /// CRC-32 (IEEE), a bit at a time.
    pub fn crc(bytes: &[u8]) -> u32 {
        let mut c = !0u32;
        for &byte in bytes {
            c ^= u32::from(byte);
            for _ in 0..8 {
                c = (c >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(c & 1));
            }
        }
        !c
    }

    pub fn record(tag: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![tag];
        out.extend((payload.len() as u32).to_le_bytes());
        out.extend(crc(&[&[tag], payload].concat()).to_le_bytes());
        out.extend(payload);
        out
    }

    /// A header, `records` and the `END` that counts them.
    pub fn file(kind: u8, records: &[Vec<u8>]) -> Vec<u8> {
        let mut out = header(kind, 1);
        out.extend(records.concat());
        out.extend(record(0, &(records.len() as u32).to_le_bytes()));
        out
    }

    pub fn header(kind: u8, version: u16) -> Vec<u8> {
        let mut out = b"HIVE".to_vec();
        out.push(kind);
        out.extend(version.to_le_bytes());
        out
    }

    pub fn string(text: &str) -> Vec<u8> {
        let mut out = (text.len() as u16).to_le_bytes().to_vec();
        out.extend(text.as_bytes());
        out
    }

    pub fn state(game: &[u8]) -> Vec<u8> {
        record(1, game)
    }

    pub fn param(name: &str, value: f32) -> Vec<u8> {
        let mut payload = string(name);
        payload.extend(value.to_le_bytes());
        record(2, &payload)
    }

    pub fn region(terrain: u32, at: [i64; 3]) -> Vec<u8> {
        let mut payload = terrain.to_le_bytes().to_vec();
        for c in at {
            payload.extend(c.to_le_bytes());
        }
        record(16, &payload)
    }

    /// A `TERRAIN` record; each setting is its name, kind and value bytes.
    pub fn terrain(generator: u32, seed: u64, settings: &[(&str, u8, Vec<u8>)]) -> Vec<u8> {
        let mut payload = generator.to_le_bytes().to_vec();
        payload.extend(seed.to_le_bytes());
        payload.extend((settings.len() as u16).to_le_bytes());
        for (name, kind, value) in settings {
            payload.extend(string(name));
            payload.push(*kind);
            payload.extend(value);
        }
        record(19, &payload)
    }

    pub fn names(names: &[&str]) -> Vec<u8> {
        let mut payload = (names.len() as u16).to_le_bytes().to_vec();
        for name in names {
            payload.extend(string(name));
        }
        record(17, &payload)
    }

    /// A `CHUNK` record with the runs given as raw bytes.
    pub fn chunk(index: u16, palette: &[u16], runs: &[u8]) -> Vec<u8> {
        let mut payload = index.to_le_bytes().to_vec();
        payload.extend((palette.len() as u16).to_le_bytes());
        for name in palette {
            payload.extend(name.to_le_bytes());
        }
        payload.extend(runs);
        record(18, &payload)
    }

    /// One run of 32 768 blocks of palette entry 0.
    pub const FULL: [u8; 4] = [0x00, 0x80, 0x80, 0x02];
}
