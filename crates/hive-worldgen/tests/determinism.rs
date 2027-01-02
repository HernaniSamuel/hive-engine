//! The same seed gives the same chunks everywhere (ADR 0019): this checks the
//! committed hashes of `fingerprint` on native; the gate `worldgen-wasm`
//! checks them in WebAssembly.

mod fingerprint;

use std::collections::BTreeSet;
use std::fmt::Write as _;

use hive_world::{BlockId, ChunkBlocks, LocalPos};
use hive_worldgen::{
    GENERATOR_VERSION, Generator, Shape, ShapeContext, Stage, StageContext, StageError,
};

use fingerprint::{CASES, HASHES_VERSION, Kind, WOOD, hash};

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

/// A stage that shapes the ground into what it already is.
struct Unmoved(fn(&ShapeContext<'_>) -> Option<Shape>);

impl Stage for Unmoved {
    // The trait ties the name to `self`.
    #[allow(clippy::unnecessary_literal_bound)]
    fn name(&self) -> &str {
        "test:unmoved"
    }

    fn run(&self, _: &StageContext<'_>, _: &mut ChunkBlocks) -> Result<(), StageError> {
        Ok(())
    }

    fn shapes(&self) -> Option<u16> {
        Some(256)
    }

    fn shape(&self, column: &ShapeContext<'_>) -> Result<Option<Shape>, StageError> {
        Ok((self.0)(column))
    }
}

#[test]
fn a_shape_that_changes_nothing_leaves_every_hash() {
    let as_given = |column: &ShapeContext<'_>| {
        let given = column.given();
        let mut shape = Shape::new();
        for z in 0..32 {
            for x in 0..32 {
                shape.set(x, z, given.at(x, z).height, None);
            }
        }
        Some(shape)
    };
    for shape in [
        |_: &ShapeContext<'_>| None,
        |_: &ShapeContext<'_>| Some(Shape::new()),
        as_given,
    ] {
        for case in CASES {
            let (def, pos, ..) = case.request();
            let stages: Vec<Box<dyn Stage>> = vec![Box::new(Unmoved(shape))];
            let mut blocks = ChunkBlocks::new();
            Generator::with_game_stages(&def, stages, Vec::new())
                .generate(pos, &mut blocks)
                .expect("no stage fails");
            assert_eq!(hash(&blocks), case.expected, "{}", case.name);
        }
    }
}

/// The blocks with air right above them in the chunk: what is on top of the
/// ground there.
fn tops_of(blocks: &ChunkBlocks) -> BTreeSet<BlockId> {
    let mut top = BTreeSet::new();
    for (local, id) in blocks.blocks() {
        if id != BlockId::AIR
            && let Some(above) = LocalPos::new(local.x(), local.y() + 1, local.z())
            && blocks.get(above) == BlockId::AIR
        {
            top.insert(id);
        }
    }
    top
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
            Kind::Mixed(tops) => {
                let top = tops_of(&blocks);
                for &id in tops {
                    let id = BlockId::from_bits(id);
                    assert!(top.contains(&id), "{}: no {id:?} on top", case.name);
                }
                assert!(count(BlockId::AIR) > 0, "{}: no air", case.name);
            }
            Kind::Trees(holds) | Kind::Sea(holds) => {
                for &id in holds {
                    assert!(
                        count(BlockId::from_bits(id)) > 0,
                        "{}: no block {id}",
                        case.name
                    );
                }
            }
            Kind::Border(leaves) | Kind::Corner(leaves) => {
                assert_eq!(count(BlockId::from_bits(WOOD)), 0, "{}", case.name);
                let edge = |v: u8| v == 0 || v == 31;
                let reaches = blocks.blocks().any(|(local, id)| {
                    id == BlockId::from_bits(leaves)
                        && match case.kind {
                            Kind::Corner(_) => edge(local.x()) && edge(local.z()),
                            _ => edge(local.x()) || edge(local.z()),
                        }
                });
                assert!(reaches, "{}: no leaves at the edge", case.name);
            }
        }
    }
}

#[test]
fn the_cases_cover_enough_and_no_two_surfaces_are_alike() {
    assert!(CASES.len() >= 8);
    let surfaces: Vec<_> = CASES
        .iter()
        .filter(|c| !matches!(c.kind, Kind::Sky | Kind::Deep))
        .collect();
    // Two alike would mean a seed, a setting or a position was ignored, or a
    // hash that tells chunks apart badly.
    for (i, a) in surfaces.iter().enumerate() {
        for b in &surfaces[..i] {
            assert_ne!(a.expected, b.expected, "{} and {}", a.name, b.name);
        }
    }
}
