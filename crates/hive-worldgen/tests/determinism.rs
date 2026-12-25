//! The same seed gives the same chunks everywhere (ADR 0019): this checks the
//! committed hashes of `fingerprint` on native; the gate `worldgen-wasm`
//! checks them in WebAssembly.

mod fingerprint;

use std::fmt::Write as _;

use hive_world::BlockId;
use hive_worldgen::GENERATOR_VERSION;

use fingerprint::{CASES, HASHES_VERSION, Kind, hash};

#[test]
fn the_hashes_are_of_the_generators_version() {
    assert_eq!(HASHES_VERSION, GENERATOR_VERSION);
}

#[test]
fn every_case_has_its_committed_hash() {
    // All the mismatches at once, with the values a deliberate change commits.
    let mut wrong = String::new();
    for case in CASES {
        let (blocks, ..) = case.generate();
        let found = hash(&blocks);
        if found != case.expected {
            writeln!(
                wrong,
                "{}: {found:#018x}, committed {:#018x}",
                case.name, case.expected
            )
            .expect("writing to a string");
        }
    }
    assert!(
        wrong.is_empty(),
        "the generator's output changed (raise GENERATOR_VERSION and HASHES_VERSION with the \
         hashes):\n{wrong}"
    );
}

#[test]
fn every_case_is_the_kind_of_chunk_it_says() {
    for case in CASES {
        let (blocks, surface, rock) = case.generate();
        let count = |wanted: BlockId| blocks.blocks().filter(|&(_, id)| id == wanted).count();
        let all = blocks.blocks().count();
        match case.kind {
            Kind::Surface => {
                assert!(count(surface) > 0, "{}: no surface", case.name);
                assert!(count(BlockId::AIR) > 0, "{}: no air", case.name);
            }
            Kind::Sky => assert_eq!(count(BlockId::AIR), all, "{}", case.name),
            Kind::Deep => assert_eq!(count(rock), all, "{}", case.name),
        }
    }
}

#[test]
fn the_cases_cover_enough_and_no_two_surfaces_are_alike() {
    assert!(CASES.len() >= 8);
    let surfaces: Vec<_> = CASES.iter().filter(|c| c.kind == Kind::Surface).collect();
    // Two alike would mean a seed, a setting or a position was ignored, or a
    // hash that tells chunks apart badly.
    for (i, a) in surfaces.iter().enumerate() {
        for b in &surfaces[..i] {
            assert_ne!(a.expected, b.expected, "{} and {}", a.name, b.name);
        }
    }
}
