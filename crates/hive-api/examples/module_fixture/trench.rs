//! The fixture's stage `fixture:trench`, which has a map and shapes the ground
//! (ADRs 0059 and 0060): in each region of 16×16 chunks a trench 8 blocks wide
//! and 6 deep goes from the west side to the east one, where the land is lowest.
//! That takes the ground of the whole region, which no chunk could look at by
//! itself. It writes no block, unless it is to ask for what is far.

use hive_api::{
    BlockId, CHUNK_SIZE, Grid, LocalPos, MapRegion, ShapeColumn, StageChunk, StageDef, StageId,
    StageWorld, Stages,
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
/// How far to the east [`Trench::far`] asks for the ground, in chunks: two
/// regions and a half, so that no chunk around the one that asks needs it.
const FAR: i64 = 40;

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
    /// The row of the grid every trench takes, in place of the lowest.
    pub(crate) row: Option<u8>,
    /// The bytes each region has, in place of the two it needs: those, as far as
    /// they fit, and then [`filler`]. With fewer there is no trench. The stage
    /// then reads its region in every chunk too, and checks it.
    pub(crate) bytes: Option<usize>,
    /// Whether it reads the region to the east of a chunk column's own, where
    /// its own is meant, and asks for the ground [`FAR`] away in every chunk.
    pub(crate) far: bool,
    /// Its seed and the depth in the world it was started for.
    pub(crate) world: Option<(u64, u8)>,
}

/// The byte of a region at `index`, past the two that say where the trench is.
/// The period is odd, so a piece that is out of place shows.
fn filler(index: usize) -> u8 {
    (index % 251) as u8
}

impl Trench {
    /// The row and the depth that a `region` holds, if it has a trench.
    fn read(&self, region: Option<Vec<u8>>) -> Option<[u8; 2]> {
        let region = region?;
        if let Some(bytes) = self.bytes {
            assert_eq!(region.len(), bytes, "the region comes back whole");
            let mut rest = region.iter().enumerate().skip(2);
            assert!(rest.all(|(index, &byte)| byte == filler(index)));
        }
        region.first_chunk().copied()
    }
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

    /// Nothing but what [`bytes`](Self::bytes) and [`far`](Self::far) ask for.
    fn run(&mut self, _: StageId, chunk: &mut StageChunk<'_>) {
        if self.bytes.is_some() {
            self.read(chunk.map(0, 0));
        }
        if !self.far {
            return;
        }
        // No region east of this one may be there yet, nor the far column.
        let at = chunk.position();
        let side = i64::from(CHUNK_SIZE);
        let ground = chunk.ground((at.x() + FAR) * side, at.z() * side);
        if let Some(ground) = ground
            && let Some([row, depth]) = self.read(chunk.map(4, 0))
        {
            // What it was told is where it writes.
            let y = ground.height.rem_euclid(side) as u8;
            let local = LocalPos::new(row % CHUNK_SIZE as u8, y, depth);
            chunk.set(local.expect("in a chunk"), self.block);
        }
    }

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
        let mut region = vec![self.row.unwrap_or(lowest as u8), depth];
        if let Some(bytes) = self.bytes {
            region.truncate(bytes);
            region.extend((region.len()..bytes).map(filler));
        }
        region
    }

    fn shape(&mut self, _: StageId, column: &mut ShapeColumn<'_>) {
        // Nothing of the ground is asked for where no trench is.
        let region = column.map(i32::from(self.far), 0);
        let Some([row, depth]) = self.read(region) else {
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
