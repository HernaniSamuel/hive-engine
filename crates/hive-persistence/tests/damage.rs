//! Bad files are refused with their name, never with a panic: cuts, changed
//! bytes and every kind of damage the crate docs list.

// Clippy exempts `unwrap` only inside `#[test]` functions; a helper may stop at
// the first error, as a test does.
#![allow(clippy::unwrap_used)]

mod common;

use common::hand::{self, FULL, chunk, file, header, names, param, record, region, state, terrain};
use common::{files, version_1};
use hive_persistence::{Save, SaveError};

const WORLD: &str = "world.hive";
const REGION: &str = "region.0.0.0.0.hive";

fn open(name: &str, bytes: Vec<u8>) -> Result<Save, SaveError> {
    Save::open(vec![(name.to_owned(), bytes)])
}

#[track_caller]
fn damaged(name: &str, bytes: Vec<u8>, what: &str) {
    match open(name, bytes) {
        Err(SaveError::Damaged { file, reason }) => {
            assert_eq!(file, name);
            assert!(reason.contains(what), "{reason:?} should say {what:?}");
        }
        other => panic!("expected damage ({what}), got {other:?}"),
    }
}

/// A world file with these records.
fn world(records: &[Vec<u8>]) -> Vec<u8> {
    file(0, records)
}

/// A region of terrain 0 at the origin with these records after `REGION`.
fn region_of(rest: &[Vec<u8>]) -> Vec<u8> {
    let mut records = vec![region(0, [0; 3])];
    records.extend_from_slice(rest);
    file(1, &records)
}

/// One name, `game:stone`, and these chunk records.
fn with_chunks(chunks: &[Vec<u8>]) -> Vec<u8> {
    let mut records = vec![names(&["game:stone"])];
    records.extend_from_slice(chunks);
    region_of(&records)
}

#[test]
fn the_hand_written_files_are_the_ones_the_crate_writes() {
    let changes = version_1().take_changes();
    for (name, bytes) in files(&changes) {
        assert!(open(&name, bytes).is_ok(), "{name}");
    }
    let registry = common::registry(&common::BLOCKS);
    let mut save = Save::new();
    let written = hive_persistence::TerrainId::WRITTEN;
    let stone = common::chunk(&registry, |_, _, _| "game:stone");
    save.set_chunk(
        written,
        common::pos(17, 0, 0),
        Some(stone.content()),
        &registry,
    );
    save.set_state(vec![7], vec![("game:a".to_owned(), 1.5)]);
    let changes = save.take_changes();
    let made = files(&changes);
    let by_hand = file(
        1,
        &[
            region(0, [1, 0, 0]),
            names(&["game:stone"]),
            chunk(1, &[0], &FULL),
        ],
    );
    assert_eq!(made[0].0, "region.0.1.0.0.hive");
    assert_eq!(made[0].1, by_hand);
    assert_eq!(made[1].1, world(&[state(&[7]), param("game:a", 1.5)]));
}

#[test]
fn every_prefix_of_a_file_is_refused() {
    for (name, bytes) in files(&version_1().take_changes()) {
        for len in 0..bytes.len() {
            assert!(
                matches!(
                    open(&name, bytes[..len].to_vec()),
                    Err(SaveError::Damaged { .. })
                ),
                "{name} cut to {len}"
            );
        }
    }
}

#[test]
fn every_byte_of_a_small_file_changed_is_refused() {
    let small = [
        (
            REGION,
            region_of(&[names(&["game:stone"]), chunk(5, &[0], &FULL)]),
        ),
        (WORLD, world(&[state(b"ab"), param("game:a", 1.0)])),
        (
            "region.1.0.0.0.hive",
            file(
                1,
                &[
                    region(1, [0; 3]),
                    terrain(1, 2, &[("terrain.rock", 2, hand::string("game:stone"))]),
                    names(&["hive:air"]),
                    chunk(0, &[0], &FULL),
                ],
            ),
        ),
    ];
    for (name, bytes) in small {
        assert!(open(name, bytes.clone()).is_ok(), "{name}");
        for at in 0..bytes.len() {
            for delta in 1..=255u8 {
                let mut changed = bytes.clone();
                changed[at] ^= delta;
                assert!(open(name, changed).is_err(), "{name}: byte {at} ^ {delta}");
            }
        }
    }
}

#[test]
fn a_newer_version_is_too_new_and_zero_is_damage() {
    for version in [2, 300, u16::MAX] {
        let mut bytes = header(0, version);
        bytes.extend(b"whatever a later format holds");
        assert_eq!(
            open(WORLD, bytes).unwrap_err(),
            SaveError::TooNew {
                file: WORLD.to_owned(),
                version
            }
        );
    }
    let mut zero = world(&[state(b"")]);
    zero[5] = 0;
    damaged(WORLD, zero, "version");
}

#[test]
fn a_file_that_is_not_one_of_the_save_is_refused() {
    damaged(WORLD, Vec::new(), "soon");
    damaged(WORLD, b"EVIH\x00\x01\x00".to_vec(), "not a save");
    damaged(WORLD, file(2, &[]), "kind of file");
    let good = world(&[state(b"")]);
    damaged("world2.hive", good.clone(), "name");
    damaged(REGION, good.clone(), "name");
    let region = region_of(&[names(&[])]);
    damaged(WORLD, region.clone(), "name");
    damaged("region.0.0.0.1.hive", region.clone(), "name");
    damaged("region.1.0.0.0.hive", region, "name");
    let twice = vec![(WORLD.to_owned(), good.clone()), (WORLD.to_owned(), good)];
    assert!(matches!(Save::open(twice), Err(SaveError::Damaged { .. })));
}

#[test]
fn records_that_do_not_hold_together_are_refused() {
    let mut flipped = world(&[state(b"abc")]);
    flipped[16] ^= 1;
    damaged(WORLD, flipped, "checksum");

    let mut after = world(&[state(b"")]);
    after.push(0);
    damaged(WORLD, after, "after the end");

    let mut extra = header(0, 1);
    extra.extend(state(b""));
    extra.extend(record(0, &2u32.to_le_bytes()));
    damaged(WORLD, extra, "missing or extra");

    let mut long_end = header(0, 1);
    long_end.extend(state(b""));
    long_end.extend(record(0, &[1, 0, 0, 0, 0]));
    damaged(WORLD, long_end, "left over");

    damaged(WORLD, world(&[state(b""), record(99, b"")]), "unknown");
    damaged(WORLD, world(&[]), "no game state");
    damaged(WORLD, world(&[param("game:a", 1.0), state(b"")]), "order");
    damaged(WORLD, world(&[state(b""), state(b"")]), "order");
    damaged(
        WORLD,
        world(&[state(b""), param("game:b", 1.0), param("game:a", 1.0)]),
        "order",
    );
    damaged(
        WORLD,
        world(&[state(b""), param("game:a", 1.0), param("game:a", 2.0)]),
        "repeated",
    );
    let mut long = hand::string("game:a");
    long.extend([0; 5]);
    damaged(WORLD, world(&[state(b""), record(2, &long)]), "left over");
    for name in ["gravity", "Game:a", "game:a b"] {
        damaged(WORLD, world(&[state(b""), param(name, 0.0)]), "name");
    }
    let mut not_utf8 = 1u16.to_le_bytes().to_vec();
    not_utf8.extend([0xFF, 0, 0, 0, 0]);
    damaged(WORLD, world(&[state(b""), record(2, &not_utf8)]), "UTF-8");

    damaged(REGION, file(1, &[]), "no region");
    damaged(REGION, file(1, &[names(&[]), region(0, [0; 3])]), "order");
    damaged(REGION, region_of(&[]), "no block names");
    damaged(REGION, region_of(&[chunk(0, &[0], &FULL)]), "order");
    damaged(REGION, region_of(&[names(&[]), names(&[])]), "order");
    damaged(
        REGION,
        region_of(&[terrain(1, 1, &[]), names(&[])]),
        "order",
    );
    damaged(
        "region.1.0.0.0.hive",
        file(1, &[region(1, [0; 3]), names(&[])]),
        "order",
    );
    let mut padded = 0u32.to_le_bytes().to_vec();
    padded.extend([0; 25]);
    damaged(
        REGION,
        file(1, &[record(16, &padded), names(&[])]),
        "left over",
    );
}

#[test]
fn bad_block_names_and_terrain_records_are_refused() {
    for name in ["stone", "game:", "hive:stone"] {
        damaged(REGION, region_of(&[names(&[name])]), "block name");
    }
    damaged(
        REGION,
        region_of(&[names(&["game:a", "game:a"])]),
        "repeated",
    );
    // A count the file does not hold.
    damaged(
        REGION,
        region_of(&[record(17, &u16::MAX.to_le_bytes())]),
        "soon",
    );

    let with = |settings: &[(&str, u8, Vec<u8>)]| {
        file(1, &[region(1, [0; 3]), terrain(1, 0, settings), names(&[])])
    };
    let name = "region.1.0.0.0.hive";
    let u = 4u32.to_le_bytes().to_vec();
    assert!(open(name, with(&[("b", 1, u.clone()), ("c", 1, u.clone())])).is_ok());
    damaged(
        name,
        with(&[("b", 1, u.clone()), ("b", 1, u.clone())]),
        "repeated",
    );
    damaged(
        name,
        with(&[("c", 1, u.clone()), ("b", 1, u.clone())]),
        "order",
    );
    damaged(name, with(&[("b", 3, u.clone())]), "kind of setting");
    damaged(
        name,
        with(&[("b", 2, hand::string("hive:x"))]),
        "block name",
    );
    damaged(name, with(&[("b", 1, vec![0; 5])]), "left over");
}

#[test]
fn chunks_that_are_out_of_range_or_incomplete_are_refused() {
    let good = chunk(0, &[0], &FULL);
    assert!(open(REGION, with_chunks(std::slice::from_ref(&good))).is_ok());
    let bad = |c: Vec<u8>, what: &str| damaged(REGION, with_chunks(&[c]), what);
    bad(chunk(4096, &[0], &FULL), "outside its region");
    bad(chunk(0, &[1], &FULL), "names no block");
    bad(
        chunk(0, &[0], &[1, 0x80, 0x80, 0x02]),
        "outside the palette",
    );
    bad(chunk(0, &[], &FULL), "outside the palette");
    bad(chunk(0, &[0], &[0, 0]), "length");
    bad(chunk(0, &[0], &[0, 0x81, 0x80, 0x02]), "length");
    bad(chunk(0, &[0], &[0, 0x80, 0x80, 0x02, 0, 1]), "length");
    bad(chunk(0, &[0], &[0, 0xFF, 0xFF, 0x01]), "fill");
    bad(chunk(0, &[0], &[]), "fill");
    bad(chunk(0, &[0], &[0, 0x80]), "soon");
    bad(chunk(0, &[0], &[0, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F]), "varint");
    // A palette longer than the record.
    let mut short = 0u16.to_le_bytes().to_vec();
    short.extend(u16::MAX.to_le_bytes());
    bad(record(18, &short), "palette");
    damaged(
        REGION,
        with_chunks(&[good.clone(), good.clone()]),
        "repeated",
    );
    damaged(REGION, with_chunks(&[chunk(1, &[0], &FULL), good]), "order");
}

#[test]
fn a_block_name_above_128_bytes_is_refused() {
    let name = |len: usize| format!("game:{}", "a".repeat(len - 5));
    let listed = |len: usize| region_of(&[names(&[&name(len)])]);
    let in_terrain = |len: usize| {
        file(
            1,
            &[
                region(1, [0; 3]),
                terrain(1, 2, &[("terrain.rock", 2, hand::string(&name(len)))]),
                names(&[]),
            ],
        )
    };
    assert!(open(REGION, listed(128)).is_ok());
    damaged(REGION, listed(129), "invalid block name");
    assert!(open("region.1.0.0.0.hive", in_terrain(128)).is_ok());
    damaged("region.1.0.0.0.hive", in_terrain(129), "invalid block name");
}

#[test]
fn a_region_outside_the_world_is_refused() {
    // The chunks are 2^58 either way; a region holds 16 of them.
    let edge = (1_i64 << 58) / 16;
    for c in [edge - 1, -edge] {
        let bytes = file(1, &[region(0, [0, c, 0]), names(&[])]);
        assert!(
            open(&format!("region.0.0.{c}.0.hive"), bytes).is_ok(),
            "{c}"
        );
    }
    for c in [edge, -edge - 1, i64::MIN, i64::MAX] {
        let bytes = file(1, &[region(0, [0, c, 0]), names(&[])]);
        damaged(
            &format!("region.0.0.{c}.0.hive"),
            bytes,
            "outside the world",
        );
    }
}

#[test]
fn two_regions_of_one_terrain_must_have_one_record() {
    let region_with = |x: i64, seed: u64, generator: u32| {
        (
            format!("region.1.{x}.0.0.hive"),
            file(
                1,
                &[
                    region(1, [x, 0, 0]),
                    terrain(generator, seed, &[]),
                    names(&[]),
                ],
            ),
        )
    };
    assert!(Save::open(vec![region_with(0, 5, 1), region_with(1, 5, 1)]).is_ok());
    for other in [region_with(1, 6, 1), region_with(1, 5, 2)] {
        let result = Save::open(vec![region_with(0, 5, 1), other]);
        match result {
            Err(SaveError::Damaged { file, reason }) => {
                assert_eq!(file, "region.1.1.0.0.hive");
                assert!(reason.contains("one id"), "{reason}");
            }
            other => panic!("{other:?}"),
        }
    }
}

/// A file from a hostile source can hold the last id: a new terrain still gets
/// one.
#[test]
fn the_last_terrain_id_leaves_room_for_another() {
    let bytes = file(
        1,
        &[region(u32::MAX, [0; 3]), terrain(1, 5, &[]), names(&[])],
    );
    let mut save = open("region.4294967295.0.0.0.hive", bytes).unwrap();
    let new = save.terrain(hive_persistence::TerrainRecord {
        generator: 1,
        seed: 6,
        settings: Vec::new(),
    });
    assert_ne!(new, hive_persistence::TerrainId::WRITTEN);
    assert_eq!(save.generator(new), Some(1));
}
