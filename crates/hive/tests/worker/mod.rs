//! The worlds that `tests/web_workers.rs` has made twice: on native, and by the
//! Web Workers of the example `worker_cases`. Their text is compared.

use hive::{CHUNK_SIZE, Options, Program, Runner, WorldPos};

/// How far the worlds reach from their centre, in chunks.
pub(crate) const RADIUS: i64 = 3;

/// The centre of the world of [`ball`], in chunks. The stage's ball is at height
/// 232 in the cell of 8 by 8 chunk columns this is the middle of.
pub(crate) const BALL: [i64; 3] = [4, 7, 4];

/// The centre of the world of [`trench`], in chunks.
pub(crate) const TRENCH: [i64; 3] = [4, 0, 4];

/// The centre of the worlds of the two modules in the text format.
pub(crate) const FILLED: [i64; 3] = [0, 0, 0];

/// The options of `hive-api`'s fixture for a land of one biome with the ball of
/// its stage half in the ground: the stage asks for the ground, and for the
/// blocks of the chunks that are part ground. With `fails` it panics on the
/// chunk in the middle.
pub(crate) fn ball(fails: bool) -> Options {
    let [x, y, z] = BALL;
    let options = land(230, BALL)
        .with("ball", "1")
        .with("ball_block", "fixture:glass");
    if fails {
        options.with("ball_fails", &format!("{x}:{y}:{z}"))
    } else {
        options
    }
}

/// The same for a land at height 10 with a trench in the middle, from west to
/// east: in each chunk the stage asks for the ground of a far column, which is
/// shaped by what a region farther still says, so that three instances of the
/// module run one inside the other. A region takes two questions.
pub(crate) fn trench() -> Options {
    land(10, TRENCH)
        .with("trench", "1")
        .with("trench_block", "fixture:glass")
        // The blocks of z 144 to 151, in the chunks of z 4.
        .with("trench_row", "18")
        .with("trench_bytes", "65538")
        .with("trench_far", "1")
}

/// The options of the fixture for a land of one biome at `height`, seen around
/// the chunk `center`.
fn land(height: i64, center: [i64; 3]) -> Options {
    let [x, y, z] = center;
    Options::new()
        .with("blocks", "fixture:stone,fixture:glass")
        .with("land", "biomes")
        .with("biomes", &format!("fixture:plain={height}"))
        .with("terrain", "fixture:stone")
        .with("view", &format!("{x}:{y}:{z}:{RADIUS}"))
        .with("calls", "0")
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
pub(crate) fn text<P: Program>(runner: &Runner<P>, center: [i64; 3]) -> String {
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
