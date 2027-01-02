//! The fixture's stages `fixture:first` and `fixture:second`, which shape the
//! ground of the same chunk columns one after the other (ADR 0060): in the row
//! of local z 1 of each, the second one takes away, leaves and adds to what the
//! first one set. Neither has a map or writes a block.

use hive_api::{BlockId, Ground, ShapeColumn, StageChunk, StageDef, StageId, StageWorld, Stages};

/// The most blocks the first moves the ground by, and the second.
pub(crate) const LIMITS: [u16; 2] = [3, 5];

/// The two stages, in the order the terrain lists them.
pub(crate) fn declarations() -> [StageDef; 2] {
    let stage = |name: &str, limit| StageDef {
        name: name.to_owned(),
        version: 1,
        ground: Some(limit),
        ..StageDef::default()
    };
    let [first, second] = LIMITS;
    [
        stage("fixture:first", first),
        stage("fixture:second", second),
    ]
}

/// The code of both.
#[derive(Clone, Debug)]
pub(crate) struct Pair {
    pub(crate) first: StageId,
    /// The top block each names.
    pub(crate) blocks: [BlockId; 2],
}

impl Stages for Pair {
    fn copy(&self) -> Box<dyn Stages> {
        Box::new(self.clone())
    }

    fn start(&mut self, _: &StageWorld) {}

    fn run(&mut self, _: StageId, _: &mut StageChunk<'_>) {}

    fn shape(&mut self, stage: StageId, column: &mut ShapeColumn<'_>) {
        let [paving, other] = self.blocks;
        if stage == self.first {
            for x in [0, 31] {
                // The last one counts.
                column.set(x, 1, -500, Some(other));
                let height = column.given(x, 1).height;
                column.set(x, 1, height + 3, Some(paving));
            }
            return;
        }
        let given = |x| -> Ground { column.given(x, 1) };
        // It is given what the first one set, and the rest as the land has it.
        let (paved, land) = (given(31), given(2));
        assert_eq!(paved.surface, paving);
        // (0, 1) stays as the first one left it. The land's own block takes the
        // one it named away.
        column.set(31, 1, paved.height + 90, None);
        column.set(2, 1, land.height - 2, Some(other));
        // Beyond an `i32`, whose low 32 bits are those of the height given.
        column.set(4, 1, land.height + (1 << 32), None);
        column.set(5, 1, land.height - (1 << 32), None);
    }
}
