//! The fixture's stage of generation, `fixture:ball`: a ball of one block in
//! each cell of 8×8 chunk columns, high over the land. It has no noise, since
//! `hive-api` depends on no crate of HIVE, and writes as an island would: block
//! by block, over air alone, knowing the ground under it.

use hive_api::{
    BlockId, CHUNK_SIZE, ChunkPos, LocalPos, StageChunk, StageDef, StageId, StageWorld, Stages,
};

/// Blocks on a side of a chunk.
const CHUNK: i64 = CHUNK_SIZE as i64;
/// Blocks on a side of a cell: 8 chunks.
const CELL: i64 = 8 * CHUNK;
/// The largest radius, in blocks, and the distance a ball's middle keeps from
/// the sides of its cell, so that no ball is in two.
const RADIUS: i64 = 40;
/// The height of the middle of every ball.
pub(crate) const HEIGHT: i64 = 232;

/// The stage, of the version given: another one is another terrain. Its value is
/// the radius.
pub(crate) fn declaration(version: u32) -> StageDef {
    StageDef {
        name: "fixture:ball".to_owned(),
        version,
        values: vec!["radius".to_owned()],
        ..StageDef::default()
    }
}

/// The code of the stage.
#[derive(Clone, Debug)]
pub(crate) struct Ball {
    pub(crate) id: StageId,
    /// What a ball is made of, which no terrain is told apart by: another block
    /// is what new code under the same version would be.
    pub(crate) block: BlockId,
    /// The chunk it panics on.
    pub(crate) fails: Option<ChunkPos>,
    /// Whether it panics as it starts.
    pub(crate) fails_to_start: bool,
    /// Its seed and the radius in the world it was started for.
    pub(crate) world: Option<(u64, i64)>,
}

/// The constants of `SplitMix64` (Steele, Lea and Flood, 2014).
pub(crate) fn mix(seed: u64) -> u64 {
    let mut z = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// The middle of the ball of the cell `cell`, x then z, for the stage's `seed`.
pub(crate) fn middle(seed: u64, cell: [i64; 2]) -> [i64; 2] {
    let drawn = mix(mix(seed ^ cell[0] as u64) ^ cell[1] as u64);
    // Halves of the number, each below 2^32.
    let [x, z] = [drawn >> 32, drawn & 0xffff_ffff].map(|half| {
        let places = CELL - 2 * RADIUS;
        RADIUS + half as i64 % places
    });
    [cell[0] * CELL + x, cell[1] * CELL + z]
}

/// How far `middle` is from the nearest of a chunk's blocks that start at
/// `first`, on one axis.
fn distance(middle: i64, first: i64) -> i64 {
    middle - middle.clamp(first, first + CHUNK - 1)
}

impl Stages for Ball {
    fn copy(&self) -> Box<dyn Stages> {
        Box::new(Self {
            world: None,
            ..self.clone()
        })
    }

    fn start(&mut self, world: &StageWorld) {
        assert!(!self.fails_to_start, "the fixture panics in stages");
        let stage = world.stages.iter().find(|stage| stage.stage == self.id);
        self.world = stage.map(|stage| {
            let radius = stage.values.first().copied().unwrap_or(0.0);
            // A float converts to the nearest integer there is.
            (stage.seed, (radius as i64).clamp(0, RADIUS))
        });
    }

    fn run(&mut self, _: StageId, chunk: &mut StageChunk<'_>) {
        let at = chunk.position();
        assert!(self.fails != Some(at), "the fixture panics in stage");
        let (seed, radius) = self.world.expect("started before it runs");
        let first = [at.x() * CHUNK, at.y() * CHUNK, at.z() * CHUNK];
        let [x, z] = middle(seed, [at.x().div_euclid(8), at.z().div_euclid(8)]);
        let middle = [x, HEIGHT, z];
        let nearest: i64 = (0..3)
            .map(|axis| distance(middle[axis], first[axis]).pow(2))
            .sum();
        if nearest > radius * radius {
            return;
        }
        let ground = chunk.chunk_ground(at.x(), at.z());
        let side = CHUNK_SIZE as u8;
        for z in 0..side {
            for x in 0..side {
                // Nothing at or under the ground is air.
                let top = ground.as_ref().map(|ground| ground.at(x, z).height);
                for y in 0..side {
                    let block = [0, 1, 2].map(|axis| first[axis] + i64::from([x, y, z][axis]));
                    let away: i64 = (0..3).map(|axis| (block[axis] - middle[axis]).pow(2)).sum();
                    if away > radius * radius || top.is_some_and(|top| block[1] <= top) {
                        continue;
                    }
                    let local = LocalPos::new(x, y, z).expect("in a chunk");
                    if chunk.get(local) == BlockId::AIR {
                        chunk.set(local, self.block);
                    }
                }
            }
        }
    }
}
