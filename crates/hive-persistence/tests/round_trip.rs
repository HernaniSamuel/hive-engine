//! What goes into a [`Save`] comes out of the files it writes.

// Clippy exempts `unwrap` only inside `#[test]` functions; a helper may stop at
// the first error, as a test does.
#![allow(clippy::unwrap_used)]

mod common;

use common::{BLOCKS, blocks_of, chunk, files, names_of, pos, registry, slab};
use hive_persistence::{EncodedChunk, Save, SaveError, Setting, TerrainId, TerrainRecord};
use hive_world::{Chunk, ChunkBlocks, ChunkPos};

const WRITTEN: TerrainId = TerrainId::WRITTEN;

/// Saves and opens again.
fn reopen(save: &mut Save) -> Save {
    Save::open(files(&save.take_changes())).unwrap()
}

/// Ten thousand or so blocks of three kinds at places drawn by a fixed
/// xorshift, the worst case for runs.
fn random(x: u8, y: u8, z: u8) -> &'static str {
    let mut seed = u64::from(x) | u64::from(y) << 8 | u64::from(z) << 16 | 1 << 32;
    seed ^= seed << 13;
    seed ^= seed >> 7;
    seed ^= seed << 17;
    ["hive:air", "game:stone", "game:dirt", "game:grass"][(seed % 4) as usize]
}

#[test]
fn chunks_of_one_block_terrain_random_blocks_and_air_come_back_equal() {
    let registry = registry(&BLOCKS);
    let cases = [
        (pos(0, 0, 0), Some(chunk(&registry, |_, _, _| "game:stone"))),
        (pos(1, 0, 0), Some(chunk(&registry, slab))),
        (pos(2, 0, 0), Some(chunk(&registry, random))),
        (pos(3, 0, 0), None),
    ];
    let mut save = Save::new();
    for (at, chunk) in &cases {
        save.set_chunk(WRITTEN, *at, chunk.as_ref().map(Chunk::content), &registry);
    }
    let opened = reopen(&mut save);
    for source in [&save, &opened] {
        for (at, chunk) in &cases {
            let blocks = source.chunk(WRITTEN, *at).unwrap().decode(&registry);
            let wanted = chunk.as_ref().map_or_else(ChunkBlocks::new, blocks_of);
            assert_eq!(blocks, wanted, "{at:?}");
            // Compact: one block is stored as one.
            let compact = format!("{blocks:?}").contains("compact: true");
            let one = blocks
                .blocks()
                .all(|(_, id)| id == blocks.blocks().next().unwrap().1);
            assert_eq!(compact, one, "{at:?}");
        }
    }
    assert!(save.chunk(WRITTEN, pos(9, 0, 0)).is_none());
    assert!(
        save.take_changes().is_empty(),
        "nothing changed since `reopen`"
    );
}

#[test]
fn negative_regions_and_the_ends_of_chunk_pos_come_back() {
    let registry = registry(&BLOCKS);
    let chunk = chunk(&registry, slab);
    let positions = [
        pos(-1, -16, -17),
        pos(-32, 15, 16),
        pos(ChunkPos::MIN, ChunkPos::MIN, ChunkPos::MIN),
        pos(ChunkPos::MAX, ChunkPos::MAX, ChunkPos::MAX),
        pos(ChunkPos::MIN, ChunkPos::MAX, 0),
    ];
    let mut save = Save::new();
    for at in positions {
        save.set_chunk(WRITTEN, at, Some(chunk.content()), &registry);
    }
    let changes = save.take_changes();
    assert!(changes.iter().any(|f| f.name == "region.0.-1.-1.-2.hive"));
    let opened = Save::open(files(&changes)).unwrap();
    let mut found: Vec<_> = opened.chunks(WRITTEN).map(|(at, _)| at).collect();
    found.sort_unstable();
    let mut wanted = positions.to_vec();
    wanted.sort_unstable();
    assert_eq!(found, wanted);
    for at in positions {
        let blocks = opened.chunk(WRITTEN, at).unwrap().decode(&registry);
        assert_eq!(blocks, blocks_of(&chunk), "{at:?}");
    }
}

#[test]
fn names_map_to_the_ids_of_the_registry_that_reads() {
    let first = registry(&BLOCKS);
    let chunk = chunk(&first, slab);
    let mut save = Save::new();
    save.set_chunk(WRITTEN, pos(0, 0, 0), Some(chunk.content()), &first);
    let opened = reopen(&mut save);
    let second = registry(&["game:other", "game:grass", "game:dirt", "game:stone"]);
    assert_ne!(first.id("game:stone"), second.id("game:stone"));
    let blocks = opened.chunk(WRITTEN, pos(0, 0, 0)).unwrap().decode(&second);
    assert_eq!(
        names_of(&second, &blocks),
        names_of(&first, &blocks_of(&chunk))
    );
}

#[test]
#[should_panic(expected = "is not in the registry")]
fn decoding_without_a_block_the_chunk_names_panics() {
    let all = registry(&BLOCKS);
    let mut save = Save::new();
    save.set_chunk(
        WRITTEN,
        pos(0, 0, 0),
        Some(chunk(&all, slab).content()),
        &all,
    );
    save.chunk(WRITTEN, pos(0, 0, 0))
        .unwrap()
        .decode(&registry(&[]));
}

#[test]
fn a_chunk_taken_before_more_names_arrive_still_decodes() {
    let registry = registry(&BLOCKS);
    let mut save = Save::new();
    let first = chunk(&registry, |_, _, _| "game:stone");
    save.set_chunk(WRITTEN, pos(0, 0, 0), Some(first.content()), &registry);
    let taken: EncodedChunk = save.chunk(WRITTEN, pos(0, 0, 0)).unwrap();
    save.set_chunk(
        WRITTEN,
        pos(1, 0, 0),
        Some(chunk(&registry, slab).content()),
        &registry,
    );
    assert_eq!(taken.decode(&registry), blocks_of(&first));
    assert_eq!(save.block_names().len(), 4);
}

/// A job decodes a chunk on another thread.
const _: () = {
    const fn thread_safe<T: Send + Sync>() {}
    thread_safe::<EncodedChunk>();
};

#[test]
fn only_changed_files_are_listed_world_hive_last() {
    let registry = registry(&BLOCKS);
    let stone = chunk(&registry, |_, _, _| "game:stone");
    let dirt = chunk(&registry, |_, _, _| "game:dirt");
    let mut save = Save::new();
    assert!(save.take_changes().is_empty());

    save.set_state(Vec::new(), Vec::new());
    let changes = save.take_changes();
    assert_eq!(changes.len(), 1, "a new save gets its world.hive");
    assert_eq!(changes[0].name, "world.hive");

    save.set_chunk(WRITTEN, pos(0, 0, 0), Some(stone.content()), &registry);
    save.set_chunk(WRITTEN, pos(16, 0, 0), Some(stone.content()), &registry);
    save.set_state(vec![1], vec![("game:a".to_owned(), 1.0)]);
    let names: Vec<_> = save.take_changes().into_iter().map(|f| f.name).collect();
    assert_eq!(
        names,
        ["region.0.0.0.0.hive", "region.0.1.0.0.hive", "world.hive"]
    );

    // The same blocks and the same state are no change.
    save.set_chunk(WRITTEN, pos(0, 0, 0), Some(stone.content()), &registry);
    save.set_state(vec![1], vec![("game:a".to_owned(), 1.0)]);
    assert!(save.take_changes().is_empty());

    save.set_chunk(WRITTEN, pos(16, 0, 0), Some(dirt.content()), &registry);
    let names: Vec<_> = save.take_changes().into_iter().map(|f| f.name).collect();
    assert_eq!(names, ["region.0.1.0.0.hive"]);

    // Opening lists nothing.
    save.set_state(vec![2], Vec::new());
    let mut opened = reopen(&mut save);
    assert!(opened.take_changes().is_empty());
    assert_eq!(opened.state(), (&[2u8][..], &[][..]));
}

#[test]
fn parameters_are_written_in_name_order_and_non_finite_ones_are_kept() {
    let mut save = Save::new();
    let params = vec![("game:z".to_owned(), f32::NAN), ("game:a".to_owned(), -0.0)];
    save.set_state(b"g".to_vec(), params.clone());
    save.set_state(b"g".to_vec(), params);
    let changes = save.take_changes();
    assert_eq!(changes.len(), 1);
    let opened = Save::open(files(&changes)).unwrap();
    let (game, params) = opened.state();
    assert_eq!(game, b"g");
    assert_eq!(params[0].0, "game:a");
    assert_eq!(params[0].1.to_bits(), (-0.0f32).to_bits());
    assert_eq!(params[1].0, "game:z");
    assert!(params[1].1.is_nan());
}

fn record(generator: u32, seed: u64, settings: &[(&str, Setting)]) -> TerrainRecord {
    TerrainRecord {
        generator,
        seed,
        settings: settings
            .iter()
            .map(|(n, v)| ((*n).to_owned(), v.clone()))
            .collect(),
    }
}

#[test]
fn terrains_are_equal_by_seed_and_settings_by_name() {
    let block = |name: &str| Setting::Block(name.to_owned());
    let base = [
        ("terrain.amplitude", Setting::F32(24.0)),
        ("terrain.octaves", Setting::U32(4)),
        ("terrain.rock", block("game:stone")),
    ];
    let mut save = Save::new();
    let id = save.terrain(record(1, 7, &base));
    assert_ne!(id, WRITTEN);

    let mut reordered = base.clone();
    reordered.reverse();
    assert_eq!(save.terrain(record(2, 7, &reordered)), id);
    assert_eq!(save.generator(id), Some(1), "the first one is kept");

    let other_value = [
        ("terrain.amplitude", Setting::F32(25.0)),
        base[1].clone(),
        base[2].clone(),
    ];
    let other_kind = [
        ("terrain.amplitude", Setting::U32(24.0f32.to_bits())),
        base[1].clone(),
        base[2].clone(),
    ];
    let other_block = [
        base[0].clone(),
        base[1].clone(),
        ("terrain.rock", block("game:dirt")),
    ];
    let added = [
        base[0].clone(),
        base[1].clone(),
        base[2].clone(),
        ("terrain.zest", Setting::U32(0)),
    ];
    let different = [
        record(1, 8, &base),
        record(1, 7, &other_value),
        record(1, 7, &other_kind),
        record(1, 7, &other_block),
        record(1, 7, &added),
        record(1, 7, &base[..2]),
    ];
    let mut seen = vec![id];
    for other in different {
        let found = save.terrain(other.clone());
        assert!(!seen.contains(&found), "{other:?}");
        assert_eq!(save.terrain(other), found);
        seen.push(found);
    }
}

#[test]
fn terrains_and_their_chunks_come_back_and_new_ids_are_above() {
    let registry = registry(&BLOCKS);
    let stone = chunk(&registry, |_, _, _| "game:stone");
    let dirt = chunk(&registry, |_, _, _| "game:dirt");
    let a = record(
        1,
        1,
        &[("terrain.rock", Setting::Block("game:stone".into()))],
    );
    let b = record(1, 2, &[]);
    let mut save = Save::new();
    let (first, second) = (save.terrain(a.clone()), save.terrain(b.clone()));
    let at = pos(0, 0, 0);
    save.set_chunk(first, at, Some(stone.content()), &registry);
    save.set_chunk(second, at, Some(dirt.content()), &registry);
    let mut opened = reopen(&mut save);
    assert_eq!(opened.terrain(b), second);
    assert_eq!(opened.terrain(a), first);
    let get = |save: &Save, id| save.chunk(id, at).unwrap().decode(&registry);
    assert_eq!(get(&opened, first), blocks_of(&stone));
    assert_eq!(get(&opened, second), blocks_of(&dirt));
    assert_eq!(opened.chunks(first).count(), 1);
    assert!(opened.chunk(WRITTEN, at).is_none());
    let third = opened.terrain(record(1, 3, &[]));
    assert!(third > second && third > first);
}

#[test]
#[should_panic(expected = "not a terrain of this save")]
fn a_terrain_of_another_save_is_refused() {
    let registry = registry(&BLOCKS);
    let id = Save::new().terrain(record(1, 1, &[]));
    Save::new().set_chunk(id, pos(0, 0, 0), None, &registry);
}

#[test]
fn a_new_save_has_no_blocks_no_state_and_no_files() {
    let save = Save::open(Vec::new()).unwrap();
    assert!(save.block_names().is_empty());
    assert_eq!(save.state(), (&[][..], &[][..]));
    assert_eq!(save.chunks(WRITTEN).count(), 0);
    let error = SaveError::TooManyBlocks.to_string();
    assert!(error.contains("blocks"), "{error}");
}

#[test]
fn every_subset_of_a_saves_files_opens() {
    let registry = registry(&BLOCKS);
    let chunk = chunk(&registry, slab);
    let mut save = Save::new();
    let terrain = save.terrain(record(1, 1, &[]));
    for (id, at) in [
        (WRITTEN, pos(0, 0, 0)),
        (terrain, pos(0, 0, 0)),
        (terrain, pos(-40, 3, 70)),
    ] {
        save.set_chunk(id, at, Some(chunk.content()), &registry);
    }
    save.set_state(vec![3], Vec::new());
    let all = files(&save.take_changes());
    assert_eq!(all.len(), 4);
    for which in 0..1u32 << all.len() {
        let some: Vec<_> = all
            .iter()
            .enumerate()
            .filter(|(i, _)| which & (1 << i) != 0)
            .map(|(_, f)| f.clone())
            .collect();
        let regions = some.iter().filter(|(n, _)| n != "world.hive").count();
        let opened = Save::open(some).unwrap();
        let chunks = opened.chunks(WRITTEN).count() + opened.chunks(terrain).count();
        assert_eq!(chunks, regions, "{which}");
    }
}

// Each refusal below keeps the crate from writing a save that `open` would
// refuse.

#[test]
#[should_panic(expected = "a terrain setting is repeated")]
fn a_repeated_terrain_setting_is_refused() {
    let settings = [
        ("terrain.octaves", Setting::U32(4)),
        ("terrain.octaves", Setting::U32(5)),
    ];
    Save::new().terrain(record(1, 1, &settings));
}

#[test]
#[should_panic(expected = "invalid block name")]
fn a_block_setting_without_a_namespace_is_refused() {
    let settings = [("terrain.rock", Setting::Block("stone".to_owned()))];
    Save::new().terrain(record(1, 1, &settings));
}

#[test]
#[should_panic(expected = "invalid block name")]
fn a_block_setting_of_the_engines_namespace_is_refused() {
    let settings = [("terrain.rock", Setting::Block("hive:x".to_owned()))];
    Save::new().terrain(record(1, 1, &settings));
}

#[test]
#[should_panic(expected = "a parameter is repeated")]
fn a_repeated_parameter_is_refused() {
    let params = vec![("game:a".to_owned(), 1.0), ("game:a".to_owned(), 2.0)];
    Save::new().set_state(Vec::new(), params);
}

#[test]
#[should_panic(expected = "invalid parameter name")]
fn a_parameter_name_without_a_namespace_is_refused() {
    Save::new().set_state(Vec::new(), vec![("gravity".to_owned(), 1.0)]);
}
