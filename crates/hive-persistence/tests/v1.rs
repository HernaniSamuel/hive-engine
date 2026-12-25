//! The committed save of format version 1, `tests/saves/v1/`: it must open for
//! good (ADR 0030). Its content is `common::version_1`, with a region of
//! terrain 0 and one of another, a chunk of air and the game's state.

// Clippy exempts `unwrap` only inside `#[test]` functions; a helper may stop at
// the first error, as a test does.
#![allow(clippy::unwrap_used)]

mod common;

use common::{BLOCKS, GAME, PARAMS, pos, registry};
use hive_persistence::{Save, TerrainId};

const FILES: [(&str, &[u8]); 3] = [
    ("world.hive", include_bytes!("saves/v1/world.hive")),
    (
        "region.0.0.0.0.hive",
        include_bytes!("saves/v1/region.0.0.0.0.hive"),
    ),
    (
        "region.1.-1.0.0.hive",
        include_bytes!("saves/v1/region.1.-1.0.0.hive"),
    ),
];

fn committed(which: u32) -> Vec<(String, Vec<u8>)> {
    FILES
        .iter()
        .enumerate()
        .filter(|(i, _)| which & (1 << i) != 0)
        .map(|(_, (name, bytes))| ((*name).to_owned(), bytes.to_vec()))
        .collect()
}

#[test]
fn it_opens_with_the_content_expected() {
    let mut save = Save::open(committed(0b111)).unwrap();
    let registry = registry(&BLOCKS);
    let expected = common::version_1();

    assert_eq!(
        save.block_names().into_iter().collect::<Vec<_>>(),
        ["game:dirt", "game:grass", "game:stone", "hive:air"]
    );
    let (game, params) = save.state();
    assert_eq!(game, GAME);
    let params: Vec<_> = params.iter().map(|(n, v)| (n.as_str(), *v)).collect();
    assert_eq!(params, PARAMS);

    // The terrain of the file is the record it was made with.
    let terrain = save.terrain(common::record());
    assert_eq!(save.generator(terrain), Some(1));
    assert_eq!(save.generator(TerrainId::WRITTEN), None);

    for (id, positions) in [
        (TerrainId::WRITTEN, vec![pos(1, 2, 3)]),
        (terrain, vec![pos(-3, 1, 2), pos(-1, 0, 0)]),
    ] {
        let mut found: Vec<_> = save.chunks(id).collect();
        found.sort_by_key(|&(at, _)| at);
        assert_eq!(
            found.iter().map(|&(at, _)| at).collect::<Vec<_>>(),
            positions
        );
        for (at, chunk) in found {
            let wanted = expected.chunk(id, at).unwrap().decode(&registry);
            assert_eq!(chunk.decode(&registry), wanted, "{at:?}");
            assert_eq!(save.chunk(id, at).unwrap().decode(&registry), wanted);
        }
    }
    // What was stored, from the source of truth rather than the expected save.
    let slab = common::chunk(&registry, common::slab);
    let found = save.chunk(TerrainId::WRITTEN, pos(1, 2, 3)).unwrap();
    assert_eq!(found.decode(&registry), common::blocks_of(&slab));
    let air = save.chunk(terrain, pos(-1, 0, 0)).unwrap();
    assert_eq!(air.decode(&registry), hive_world::ChunkBlocks::new());
}

/// The writer of today gives the same bytes from the same calls. A new version
/// of the format keeps the test above and drops this one for version 1.
#[test]
fn the_same_content_is_written_byte_for_byte() {
    let changes = common::version_1().take_changes();
    assert_eq!(changes.len(), FILES.len());
    assert_eq!(changes.last().unwrap().name, "world.hive");
    for (name, bytes) in FILES {
        let file = changes.iter().find(|f| f.name == name).unwrap();
        assert_eq!(file.parts.concat(), bytes, "{name}");
    }
}

#[test]
fn every_subset_of_its_files_opens() {
    for which in 0..(1u32 << FILES.len()) {
        let files = committed(which);
        let has_world = which & 1 != 0;
        let mut save = Save::open(files).unwrap();
        assert_eq!(save.state().0, if has_world { GAME } else { b"" });
        assert_eq!(save.state().1.len(), if has_world { 2 } else { 0 });
        assert_eq!(
            save.chunks(TerrainId::WRITTEN).count(),
            usize::from(which & 2 != 0),
            "{which}"
        );
        let terrain = save.terrain(common::record());
        assert_eq!(
            save.chunks(terrain).count(),
            if which & 4 != 0 { 2 } else { 0 },
            "{which}"
        );
    }
}
