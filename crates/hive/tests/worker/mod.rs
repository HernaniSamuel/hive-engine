//! The worlds that `tests/web_workers.rs` has made twice: on native, and by the
//! Web Workers of the example `worker_cases`. Their text is compared.

use hive::{CHUNK_SIZE, ModuleGame, Options, Runner, WorldPos};

/// How far the worlds reach from their centre, in chunks.
pub(crate) const RADIUS: i64 = 3;

/// The centre of the world of [`ball`], in chunks. The stage's ball is at height
/// 232 in the cell of 8 by 8 chunk columns this is the middle of.
pub(crate) const BALL: [i64; 3] = [4, 7, 4];

/// The centre of the worlds of the two modules in the text format.
pub(crate) const FILLED: [i64; 3] = [0, 0, 0];

/// The options of `hive-api`'s fixture for a land of one biome with the ball of
/// its stage half in the ground: the stage asks for the ground, and for the
/// blocks of the chunks that are part ground. With `fails` it panics on the
/// chunk in the middle.
pub(crate) fn ball(fails: bool) -> Options {
    let [x, y, z] = BALL;
    let options = [
        ("blocks", "fixture:stone,fixture:glass".to_owned()),
        ("land", "biomes".to_owned()),
        ("biomes", "fixture:plain=230".to_owned()),
        ("terrain", "fixture:stone".to_owned()),
        ("view", format!("{x}:{y}:{z}:{RADIUS}")),
        ("calls", "0".to_owned()),
        ("ball", "1".to_owned()),
        ("ball_block", "fixture:glass".to_owned()),
    ]
    .iter()
    .fold(Options::new(), |options, (name, value)| {
        options.with(name, value)
    });
    if fails {
        options.with("ball_fails", &format!("{x}:{y}:{z}"))
    } else {
        options
    }
}

/// The first block of each chunk within [`RADIUS`] of `center`, in a fixed order.
pub(crate) fn chunks(center: [i64; 3]) -> impl Iterator<Item = WorldPos> {
    let side = || -RADIUS..=RADIUS;
    side()
        .flat_map(move |x| side().flat_map(move |y| side().map(move |z| [x, y, z])))
        .filter(|[x, y, z]| x * x + y * y + z * z <= RADIUS * RADIUS)
        .map(move |offset| {
            let [x, y, z] = [0, 1, 2].map(|i| (center[i] + offset[i]) * i64::from(CHUNK_SIZE));
            WorldPos::new(x, y, z)
        })
}

/// What the chunks within [`RADIUS`] of `center` hold: how many blocks there are
/// of each of the first ids, and the FNV-1a hash of every one.
pub(crate) fn text(runner: &Runner<ModuleGame>, center: [i64; 3]) -> String {
    let mut counts = [0_u32; 3];
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    let world = runner.world();
    for first in chunks(center) {
        assert!(world.is_loaded(first), "the chunk at {first:?} is loaded");
        let side = 0..i64::from(CHUNK_SIZE);
        for y in side.clone() {
            for z in side.clone() {
                for x in side.clone() {
                    let at = WorldPos::new(first.x + x, first.y + y, first.z + z);
                    let id = world.block(at).index();
                    counts[id] += 1;
                    hash = (hash ^ id as u64).wrapping_mul(0x0000_0100_0000_01b3);
                }
            }
        }
    }
    format!("{counts:?} {hash:016x}")
}
