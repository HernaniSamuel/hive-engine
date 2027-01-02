//! The fixture's stage `fixture:trench`, which has a map and shapes the ground
//! (ADRs 0059 and 0060): in each region of 16×16 chunks a trench 8 blocks wide
//! and 6 deep goes from the west side to the east one, where the land is lowest.
//! That takes the ground of the whole region, which no chunk could look at by
//! itself. It writes no block.

use hive_api::{
    BlockId, CHUNK_SIZE, Grid, MapRegion, ShapeColumn, StageChunk, StageDef, StageId, StageWorld,
    Stages,
};

use super::ball::mix;

/// Chunks on a side of a region.
const REGION: u16 = 16;
/// Columns on a side of the grid at which a map looks at the land: all that one
/// call of the engine gives.
const CELLS: u32 = 64;
/// Blocks from one of them to the next, and the width of a trench, which takes
/// one row of them: 64 make the 512 blocks of a region.
pub(crate) const WIDTH: i64 = 8;
/// The most blocks a trench goes down.
pub(crate) const DEPTH: u16 = 6;

/// The stage, of the version given. Its value is the depth, which the engine
/// brings to [`DEPTH`].
pub(crate) fn declaration(version: u32) -> StageDef {
    StageDef {
        name: "fixture:trench".to_owned(),
        version,
        values: vec!["depth".to_owned()],
        map: Some(REGION),
        ground: Some(DEPTH),
    }
}

/// The code of the stage.
#[derive(Clone, Debug)]
pub(crate) struct Trench {
    pub(crate) id: StageId,
    /// The top block of the floor of a trench.
    pub(crate) block: BlockId,
    /// Its seed and the depth in the world it was started for.
    pub(crate) world: Option<(u64, u8)>,
}

impl Stages for Trench {
    fn copy(&self) -> Box<dyn Stages> {
        Box::new(Self {
            world: None,
            ..self.clone()
        })
    }

    fn start(&mut self, world: &StageWorld) {
        let stage = world.stages.iter().find(|stage| stage.stage == self.id);
        self.world = stage.map(|stage| {
            // A float converts to the nearest integer there is.
            (stage.seed, stage.values.first().map_or(0, |&v| v as u8))
        });
    }

    fn run(&mut self, _: StageId, _: &mut StageChunk<'_>) {}

    /// The row of the grid the trench takes and how deep it is; nothing over no
    /// land.
    fn map(&mut self, _: StageId, region: &MapRegion<'_>) -> Vec<u8> {
        let (seed, depth) = self.world.expect("started before it plans");
        let [x, z] = region.origin();
        let grounds = region.grounds(&Grid {
            x,
            z,
            step: WIDTH as u32,
            columns: CELLS,
            rows: CELLS,
        });
        let Some(grounds) = grounds else {
            return Vec::new();
        };
        let height = |row: u32| -> i64 {
            let first = (row * CELLS) as usize;
            let row = &grounds[first..first + CELLS as usize];
            row.iter().map(|ground| ground.height).sum()
        };
        // On flat land every row is the lowest: the first one looked at is taken.
        let [rx, rz] = region.position();
        let drawn = mix(mix(seed ^ rx as u64) ^ rz as u64) as u32;
        let rows = (0..CELLS).map(|row| (drawn % CELLS + row) % CELLS);
        let lowest = rows.min_by_key(|&row| height(row)).unwrap_or(0);
        vec![lowest as u8, depth]
    }

    fn shape(&mut self, _: StageId, column: &mut ShapeColumn<'_>) {
        // Nothing of the ground is asked for where no trench is.
        let Some(&[row, depth]) = column.map(0, 0).as_deref() else {
            return;
        };
        let side = CHUNK_SIZE as u8;
        let first = column.position()[1].rem_euclid(REGION.into()) * i64::from(side);
        let trench = i64::from(row) * WIDTH..(i64::from(row) + 1) * WIDTH;
        for z in (0..side).filter(|&z| trench.contains(&(first + i64::from(z)))) {
            for x in 0..side {
                let floor = column.given(x, z).height - i64::from(depth);
                column.set(x, z, floor, Some(self.block));
            }
        }
    }
}
