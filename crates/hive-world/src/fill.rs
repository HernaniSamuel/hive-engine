//! Regions written whole (ADR 0045): a [`Fill`] is a [`Shape`], the block to
//! write and [`Over`] which blocks. [`World::fill`](crate::World::fill) writes
//! one into the chunks of a world, [`Fill::apply`] into blocks that are in none.
//!
//! A chunk stored as one block that the shape covers whole costs one lookup.
//! Others are written a row of x at a time, from the span of the shape in the
//! row, which for a ball is an integer square root.

use crate::chunk::{ChangedBox, ChunkBlocks};
use crate::coords::{CHUNK_SIZE, ChunkPos, WorldPos};
use crate::registry::BlockId;

/// From a chunk's first block to its last, on each axis.
const LAST: i64 = CHUNK_SIZE as i64 - 1;

/// A region of blocks. It has no size limit here: whoever takes one from a game
/// bounds it, since [`Fill::chunks`] lists every chunk it touches.
///
/// Positions past the edge of `i64` do not exist: a ball near it is cut there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// The blocks between two opposite corners, both in it, whichever corner
    /// comes first on each axis.
    Box {
        /// One corner.
        from: WorldPos,
        /// The corner opposite to it.
        to: WorldPos,
    },
    /// The blocks at `(dx, dy, dz)` from the centre with
    /// `dx² + dy² + dz² <= r² + r`: `r²` alone would leave single blocks at the
    /// poles. Radius 0 is one block.
    Ball {
        /// The middle block.
        center: WorldPos,
        /// The radius `r`, in blocks.
        radius: u32,
    },
}

/// Over which blocks a [`Fill`] writes. Air is a block like any other.
///
/// The lists are tables indexed by [`BlockId::index`], so that each block costs
/// one lookup. An id past the end of one, such as a block that a reload
/// declared after the order was given, counts as not listed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Over {
    /// Every block.
    Any,
    /// Only the blocks that are `true` in the table.
    Only(Vec<bool>),
    /// All blocks but those that are `true` in the table.
    Except(Vec<bool>),
}

impl Over {
    /// Whether a block that is `id` is written.
    fn writes(&self, id: BlockId) -> bool {
        let listed = |table: &[bool]| table.get(id.index()) == Some(&true);
        match self {
            Self::Any => true,
            Self::Only(table) => listed(table),
            Self::Except(table) => !listed(table),
        }
    }
}

/// An order to write one block over a region: what
/// [`World::fill`](crate::World::fill) carries out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fill {
    /// The region.
    pub shape: Shape,
    /// The block to write.
    pub block: BlockId,
    /// Over which blocks.
    pub over: Over,
}

impl Fill {
    /// The chunks that hold at least one block of the shape, in [`ChunkPos`]
    /// order (x, then y, then z), whatever is in them.
    pub fn chunks(&self) -> Vec<ChunkPos> {
        let (low, high) = self.shape.bounds();
        let (low, high) = (low.chunk(), high.chunk());
        let mut chunks = Vec::new();
        for x in low.x()..=high.x() {
            for y in low.y()..=high.y() {
                for z in low.z()..=high.z() {
                    // Between the chunks of two blocks, so there is one. The
                    // corners of the box around a ball hold none of it.
                    let pos = ChunkPos::new(x, y, z);
                    chunks.extend(pos.filter(|&pos| self.shape.touches(pos)));
                }
            }
        }
        chunks
    }

    /// Writes the part of the shape in the chunk at `pos` into `blocks`, which
    /// are that chunk's, and says whether a block changed. Blocks that changed
    /// and are now all equal are stored as one id.
    ///
    /// For blocks that are not in a world, so no id is checked against a
    /// registry here.
    pub fn apply(&self, pos: ChunkPos, blocks: &mut ChunkBlocks) -> bool {
        self.write(pos, blocks).is_some()
    }

    /// Whether [`write`](Self::write) would change a block of `blocks`.
    pub(crate) fn would_change(&self, pos: ChunkPos, blocks: &ChunkBlocks) -> bool {
        self.shape.touches(pos)
            && blocks.rows_would_change(
                self.block,
                |y, z| self.shape.row(pos.origin(), y, z),
                |id| self.over.writes(id),
            )
    }

    /// As [`apply`](Self::apply), giving the box around the changed blocks.
    pub(crate) fn write(&self, pos: ChunkPos, blocks: &mut ChunkBlocks) -> Option<ChangedBox> {
        if !self.shape.touches(pos) {
            return None;
        }
        blocks.write_rows(
            self.block,
            self.shape.covers(pos),
            self.over == Over::Any,
            |y, z| self.shape.row(pos.origin(), y, z),
            |id| self.over.writes(id),
        )
    }
}

/// `r² + r`, what a squared distance from the centre of a ball of radius `r`
/// may reach. It fits `u64` for every `u32`.
fn reach(radius: u32) -> u64 {
    let r = u64::from(radius);
    r * r + r
}

/// The sum of the squares of three distances, which may pass `u64`.
fn squared(distances: [u64; 3]) -> u128 {
    distances
        .into_iter()
        .map(|d| u128::from(d) * u128::from(d))
        .fold(0, u128::saturating_add)
}

/// The coordinates of a position, by axis.
fn axes(pos: WorldPos) -> [i64; 3] {
    [pos.x, pos.y, pos.z]
}

impl Shape {
    /// The lowest and highest corner of the box around the shape, cut at the
    /// edges of `i64`.
    fn bounds(&self) -> (WorldPos, WorldPos) {
        match *self {
            Self::Box { from, to } => (
                WorldPos::new(from.x.min(to.x), from.y.min(to.y), from.z.min(to.z)),
                WorldPos::new(from.x.max(to.x), from.y.max(to.y), from.z.max(to.z)),
            ),
            Self::Ball { center, radius } => {
                let r = i64::from(radius);
                let [x, y, z] = axes(center);
                (
                    WorldPos::new(
                        x.saturating_sub(r),
                        y.saturating_sub(r),
                        z.saturating_sub(r),
                    ),
                    WorldPos::new(
                        x.saturating_add(r),
                        y.saturating_add(r),
                        z.saturating_add(r),
                    ),
                )
            }
        }
    }

    /// Whether the chunk at `pos` holds a block of the shape.
    fn touches(&self, pos: ChunkPos) -> bool {
        let first = axes(pos.origin());
        let last = first.map(|c| c + LAST);
        match *self {
            Self::Box { .. } => {
                let (low, high) = self.bounds();
                let (low, high) = (axes(low), axes(high));
                (0..3).all(|a| low[a] <= last[a] && high[a] >= first[a])
            }
            Self::Ball { center, radius } => {
                // The block of the chunk nearest to the centre.
                let center = axes(center);
                let nearest = [0, 1, 2].map(|a| center[a].clamp(first[a], last[a]));
                squared([0, 1, 2].map(|a| center[a].abs_diff(nearest[a])))
                    <= u128::from(reach(radius))
            }
        }
    }

    /// Whether every block of the chunk at `pos` is in the shape.
    fn covers(&self, pos: ChunkPos) -> bool {
        let first = axes(pos.origin());
        let last = first.map(|c| c + LAST);
        match *self {
            Self::Box { .. } => {
                let (low, high) = self.bounds();
                let (low, high) = (axes(low), axes(high));
                (0..3).all(|a| low[a] <= first[a] && high[a] >= last[a])
            }
            Self::Ball { center, radius } => {
                // A ball is convex, so the corner farthest from its centre
                // decides.
                let center = axes(center);
                let farthest = [0, 1, 2].map(|a| {
                    center[a]
                        .abs_diff(first[a])
                        .max(center[a].abs_diff(last[a]))
                });
                squared(farthest) <= u128::from(reach(radius))
            }
        }
    }

    /// The first and last local x, both in the shape, of the row at local `y`
    /// and `z` of the chunk whose first block is `origin`, or `None` if the row
    /// holds no block of it.
    fn row(&self, origin: WorldPos, y: u8, z: u8) -> Option<(u8, u8)> {
        // Inside the chunk, so no sum leaves `i64`.
        let (y, z) = (origin.y + i64::from(y), origin.z + i64::from(z));
        let (low, high) = match *self {
            Self::Box { .. } => {
                let (low, high) = self.bounds();
                if y < low.y || y > high.y || z < low.z || z > high.z {
                    return None;
                }
                (low.x, high.x)
            }
            Self::Ball { center, radius } => {
                let square = |d: u64| d.checked_mul(d);
                // What is left of the reach for the distance along x.
                let left = reach(radius)
                    .checked_sub(square(center.y.abs_diff(y))?)?
                    .checked_sub(square(center.z.abs_diff(z))?)?;
                // At most the radius, so it fits.
                let half = left.isqrt() as i64;
                (center.x.saturating_sub(half), center.x.saturating_add(half))
            }
        };
        let first = low.max(origin.x);
        let last = high.min(origin.x + LAST);
        // Both are in the chunk when the row is not empty.
        (first <= last).then(|| ((first - origin.x) as u8, (last - origin.x) as u8))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::{BlockProperties, Chunk, Face, LocalPos, RegistryBuilder, World, WorldError};

    const GREY: BlockProperties = BlockProperties {
        color: [0.5; 3],
        opaque: true,
        textures: None,
    };

    /// A world with three blocks beside air.
    fn world() -> (World, [BlockId; 4]) {
        let mut builder = RegistryBuilder::new();
        let [a, b, c] = ["game:stone", "game:dirt", "game:brick"]
            .map(|name| builder.register(name, GREY).unwrap());
        (World::new(builder.build()), [BlockId::AIR, a, b, c])
    }

    fn at(x: i64, y: i64, z: i64) -> WorldPos {
        WorldPos::new(x, y, z)
    }

    fn chunk_at(x: i64, y: i64, z: i64) -> ChunkPos {
        ChunkPos::new(x, y, z).unwrap()
    }

    fn ball(center: WorldPos, radius: u32) -> Shape {
        Shape::Ball { center, radius }
    }

    fn any(shape: Shape, block: BlockId) -> Fill {
        Fill {
            shape,
            block,
            over: Over::Any,
        }
    }

    /// `xorshift64`: seeded, so a failure repeats.
    struct Random(u64);

    impl Random {
        fn below(&mut self, n: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % n
        }
    }

    /// Whether `pos` is in `shape`, from the definition alone.
    fn contains(shape: &Shape, pos: WorldPos) -> bool {
        match *shape {
            Shape::Box { from, to } => (0..3).all(|a| {
                let [f, t, p] = [from, to, pos].map(|v| axes(v)[a]);
                (f.min(t)..=f.max(t)).contains(&p)
            }),
            Shape::Ball { center, radius } => {
                let r = i128::from(radius);
                let sum: i128 = (0..3)
                    .map(|a| {
                        let d = i128::from(axes(pos)[a]) - i128::from(axes(center)[a]);
                        d.saturating_mul(d)
                    })
                    .fold(0, i128::saturating_add);
                sum <= r * r + r
            }
        }
    }

    /// The chunks around the box of `shape`, with one more on every side.
    fn around(shape: &Shape) -> Vec<ChunkPos> {
        let (low, high) = shape.bounds();
        let (low, high) = (low.chunk(), high.chunk());
        let axis =
            |low: i64, high: i64| (low - 1).max(ChunkPos::MIN)..=(high + 1).min(ChunkPos::MAX);
        let mut chunks = Vec::new();
        for x in axis(low.x(), high.x()) {
            for y in axis(low.y(), high.y()) {
                for z in axis(low.z(), high.z()) {
                    chunks.push(chunk_at(x, y, z));
                }
            }
        }
        chunks
    }

    /// Puts something at `pos`: no chunk, one of a single block in either form,
    /// an emptied one or one of mixed blocks.
    fn seed(world: &mut World, random: &mut Random, pos: ChunkPos, ids: [BlockId; 4]) {
        let id = ids[1 + random.below(3) as usize];
        let mut blocks = ChunkBlocks::new();
        match random.below(4) {
            0 => return,
            1 => blocks.fill(id),
            // An array of one id, as writes that put it back leave it.
            2 => {
                blocks.fill(id);
                let corner = LocalPos::new(31, 31, 31).unwrap();
                blocks.set(corner, BlockId::AIR);
                blocks.set(corner, id);
            }
            _ => {
                for i in 0..32_768 {
                    let id = ids[(i + i / 32 * 3 + i / 1024 * 7) % 4];
                    blocks.set(LocalPos::from_index(i), id);
                }
            }
        }
        world.replace_chunk(pos, &blocks).unwrap();
        // Some are then emptied block by block: an array of air that stays.
        if random.below(4) == 0 {
            let edits: Vec<_> = (0..32_768)
                .map(|i| (pos.block(LocalPos::from_index(i)), BlockId::AIR))
                .collect();
            world.set_blocks(&edits).unwrap();
        }
    }

    /// Every chunk of the world as it is, held so that writes copy.
    fn held(world: &World) -> std::collections::BTreeMap<ChunkPos, Arc<Chunk>> {
        world
            .chunks()
            .map(|(pos, _)| (pos, world.share_chunk(pos).unwrap()))
            .collect()
    }

    /// Fills and compares every position around the shape with a walk over the
    /// blocks as they were, and the versions and the other results with what
    /// that walk says changed.
    fn check(world: &mut World, fill: &Fill, step: &str) {
        let before = held(world);
        let version = world.version();
        let chunks = fill.chunks();
        let changed = world.fill(fill, &chunks).unwrap();

        let (mut touched, mut wanted_changed) = (Vec::new(), Vec::new());
        for pos in around(&fill.shape) {
            let old = before.get(&pos);
            let new = world.chunk(pos);
            let mut applied = old.map_or_else(ChunkBlocks::new, |c| c.content().clone());
            let (mut inside, mut faces, mut differs) = (false, [false; 6], false);
            for i in 0..32_768 {
                let local = LocalPos::from_index(i);
                let was = old.map_or(BlockId::AIR, |c| c.get(local));
                let mut wanted = was;
                if contains(&fill.shape, pos.block(local)) {
                    inside = true;
                    if fill.over.writes(was) {
                        wanted = fill.block;
                    }
                }
                let found = new.map_or(BlockId::AIR, |c| c.get(local));
                assert_eq!(found, wanted, "{step}: {pos:?} {local:?}");
                if wanted != was {
                    differs = true;
                    for face in Face::ALL {
                        let layer = if face.is_positive() { 31 } else { 0 };
                        let at = [local.x(), local.y(), local.z()][face.axis()];
                        faces[face.index() as usize] |= at == layer;
                    }
                }
            }
            if inside {
                touched.push(pos);
            }

            assert_eq!(fill.apply(pos, &mut applied), differs, "{step}: {pos:?}");
            assert!(
                applied == new.map_or_else(ChunkBlocks::new, |c| c.content().clone()),
                "{step}: apply at {pos:?}"
            );

            if differs {
                wanted_changed.push(pos);
                let new = new.expect("a changed chunk stays");
                assert_eq!(new.version(), version + 1, "{step}: {pos:?}");
                for face in Face::ALL {
                    let kept = old.map_or(0, |c| c.border_version(face));
                    let wanted = if faces[face.index() as usize] {
                        version + 1
                    } else {
                        kept
                    };
                    assert_eq!(new.border_version(face), wanted, "{step}: {pos:?} {face:?}");
                }
                let first = new.get(LocalPos::from_index(0));
                let one = new.blocks().all(|(_, id)| id == first);
                assert_eq!(new.uniform().is_some(), one, "{step}: {pos:?} is compact");
            } else {
                // Not copied, stamped or made.
                match (old, world.share_chunk(pos)) {
                    (Some(old), Some(new)) => assert!(Arc::ptr_eq(old, &new), "{step}: {pos:?}"),
                    (old, new) => assert!(old.is_none() && new.is_none(), "{step}: {pos:?}"),
                }
            }
        }
        assert_eq!(chunks, touched, "{step}: the chunks of the shape");
        assert_eq!(changed, wanted_changed, "{step}: the chunks changed");
        assert_eq!(
            world.version(),
            version + u64::from(!changed.is_empty()),
            "{step}"
        );
        let bytes: usize = world.chunks().map(|(_, c)| c.heap_bytes()).sum();
        assert_eq!(world.heap_bytes(), bytes, "{step}");
    }

    /// Every rule, with tables of every length.
    fn overs(ids: [BlockId; 4]) -> Vec<Over> {
        let table = |listed: &[BlockId]| {
            let len = listed.iter().map(|id| id.index() + 1).max().unwrap_or(0);
            let mut table = vec![false; len];
            for id in listed {
                table[id.index()] = true;
            }
            table
        };
        let [air, stone, dirt, _] = ids;
        vec![
            Over::Any,
            Over::Only(table(&[])),
            Over::Only(table(&[air])),
            Over::Only(table(&[stone, dirt])),
            Over::Except(table(&[])),
            Over::Except(table(&[air])),
            Over::Except(table(&[air, dirt])),
        ]
    }

    #[test]
    fn seeded_shapes_write_what_a_walk_over_every_position_does() {
        let mut random = Random(0x9E37_79B9_7F4A_7C15);
        // Where the shapes are: across the origin, on both sides of chunk
        // borders and at both ends of `i64`.
        let places = [
            at(0, 0, 0),
            at(-33, 31, -64),
            at(i64::MIN, i64::MIN, i64::MIN),
            at(i64::MAX, i64::MAX, i64::MAX),
            at(i64::MIN + 40, 5, i64::MAX - 3),
        ];
        for case in 0..28 {
            let (mut world, ids) = world();
            let near = axes(places[case % places.len()]);
            let point = |random: &mut Random, spread: i64| {
                let [x, y, z] =
                    near.map(|c| c.saturating_add(random.below(2 * spread as u64) as i64 - spread));
                at(x, y, z)
            };
            let shape = if case % 2 == 0 {
                // Radii up to 48 cover whole chunks.
                let radius = [0, 1, 5, 17, 33, 48][random.below(6) as usize];
                ball(point(&mut random, 8), radius)
            } else {
                Shape::Box {
                    from: point(&mut random, 40),
                    to: point(&mut random, 40),
                }
            };
            for pos in around(&shape) {
                seed(&mut world, &mut random, pos, ids);
            }
            let overs = overs(ids);
            let fill = Fill {
                shape,
                block: ids[random.below(4) as usize],
                over: overs[case % overs.len()].clone(),
            };
            check(&mut world, &fill, &format!("case {case}: {fill:?}"));
        }
    }

    #[test]
    fn a_box_of_whole_chunks_follows_every_rule() {
        let (_, ids) = world();
        let mut random = Random(1);
        for over in overs(ids) {
            for block in [ids[0], ids[1]] {
                let (mut world, ids) = world();
                let shape = Shape::Box {
                    from: at(63, 31, 31),
                    to: at(-32, 0, 0),
                };
                for pos in around(&shape) {
                    seed(&mut world, &mut random, pos, ids);
                }
                let fill = Fill {
                    shape,
                    block,
                    over: over.clone(),
                };
                check(&mut world, &fill, &format!("{fill:?}"));
            }
        }
    }

    #[test]
    fn a_ball_has_no_single_block_at_its_poles_and_radius_0_is_one_block() {
        let (mut world, [_, stone, ..]) = world();
        let fill = any(ball(at(0, 0, 0), 0), stone);
        world.fill(&fill, &fill.chunks()).unwrap();
        assert_eq!(world.block(at(0, 0, 0)), stone);
        assert_eq!(world.block(at(1, 0, 0)), BlockId::AIR);

        let shape = ball(at(0, 0, 0), 10);
        assert!(contains(&shape, at(10, 3, 0)) && !contains(&shape, at(10, 4, 0)));
        let (first, last) = shape.row(at(0, 0, 0), 0, 0).unwrap();
        assert_eq!((first, last), (0, 10));
    }

    #[test]
    fn a_chunk_covered_whole_takes_no_array() {
        let (mut world, [air, stone, dirt, _]) = world();
        let shape = Shape::Box {
            from: at(0, 0, 0),
            to: at(31, 31, 31),
        };
        // Where there was no chunk.
        world
            .fill(&any(shape, stone), &[chunk_at(0, 0, 0)])
            .unwrap();
        let chunk = world.chunk(chunk_at(0, 0, 0)).unwrap();
        assert_eq!(chunk.uniform(), Some(stone));
        assert_eq!(world.heap_bytes(), 0);

        // Over one block of a list: one lookup, and no array.
        let only = Fill {
            shape,
            block: dirt,
            over: Over::Only(vec![false, true]),
        };
        world.fill(&only, &only.chunks()).unwrap();
        assert_eq!(
            world.chunk(chunk_at(0, 0, 0)).unwrap().uniform(),
            Some(dirt)
        );

        // Over an array, with any block: it is freed, and the borders stamped
        // are those of the blocks that differed.
        world.set_block(at(0, 5, 5), stone).unwrap();
        assert_eq!(world.heap_bytes(), 65_536);
        let version = world.version();
        world.fill(&any(shape, dirt), &[chunk_at(0, 0, 0)]).unwrap();
        let chunk = world.chunk(chunk_at(0, 0, 0)).unwrap();
        assert_eq!(chunk.uniform(), Some(dirt));
        assert_eq!(world.heap_bytes(), 0);
        for face in Face::ALL {
            let stamped = chunk.border_version(face) == version + 1;
            assert_eq!(stamped, face == Face::NegX, "{face:?}");
        }

        // Emptied, it stays, for its version to tell the meshes.
        world.fill(&any(shape, air), &[chunk_at(0, 0, 0)]).unwrap();
        let chunk = world.chunk(chunk_at(0, 0, 0)).unwrap();
        assert_eq!(chunk.uniform(), Some(air));
    }

    #[test]
    fn a_chunk_held_elsewhere_is_not_copied_when_nothing_changes() {
        let (mut world, [air, stone, dirt, _]) = world();
        world.set_block(at(3, 3, 3), stone).unwrap();
        let held = world.share_chunk(chunk_at(0, 0, 0)).unwrap();
        let version = world.version();
        let around = ball(at(3, 3, 3), 4);
        let nothing = [
            // Spared, already there, and a chunk the shape does not touch.
            Fill {
                shape: around,
                block: dirt,
                over: Over::Only(vec![false, false, true]),
            },
            Fill {
                shape: ball(at(3, 3, 3), 0),
                block: stone,
                over: Over::Any,
            },
            any(ball(at(100, 0, 0), 2), stone),
        ];
        for fill in nothing {
            let chunks = [chunk_at(0, 0, 0)];
            assert_eq!(world.fill(&fill, &chunks).unwrap(), [], "{fill:?}");
            assert!(Arc::ptr_eq(&held, &world.share_chunk(chunks[0]).unwrap()));
        }
        assert_eq!(world.version(), version);

        // A change goes to a copy, and what was held keeps its blocks.
        world.fill(&any(around, air), &[chunk_at(0, 0, 0)]).unwrap();
        assert_eq!(held.get(at(3, 3, 3).local()), stone);
        assert_eq!(world.block(at(3, 3, 3)), air);
    }

    #[test]
    fn air_over_a_missing_chunk_makes_none() {
        let (mut world, [air, ..]) = world();
        let fill = any(ball(at(0, 0, 0), 40), air);
        assert!(fill.chunks().len() > 8);
        assert_eq!(world.fill(&fill, &fill.chunks()).unwrap(), []);
        assert_eq!(world.chunks().count(), 0);
        assert_eq!(world.version(), 0);
    }

    #[test]
    fn only_the_chunks_given_are_written_and_once_each() {
        let (mut world, [_, stone, ..]) = world();
        let fill = any(ball(at(0, 0, 0), 3), stone);
        assert_eq!(fill.chunks().len(), 8);
        let given = [chunk_at(0, 0, 0), chunk_at(5, 5, 5), chunk_at(0, 0, 0)];
        assert_eq!(world.fill(&fill, &given).unwrap(), [chunk_at(0, 0, 0)]);
        assert_eq!(world.chunks().count(), 1);
        assert_eq!(world.block(at(0, 0, 0)), stone);
        assert_eq!(world.block(at(-1, 0, 0)), BlockId::AIR);
    }

    #[test]
    fn a_block_past_the_end_of_a_table_is_not_listed() {
        let (mut world, [_, _, dirt, brick]) = world();
        let fill = |over| Fill {
            shape: ball(at(0, 0, 0), 0),
            block: dirt,
            over,
        };
        world.set_block(at(0, 0, 0), brick).unwrap();
        let chunks = [chunk_at(0, 0, 0)];
        let table = vec![false, true];
        assert_eq!(
            world
                .fill(&fill(Over::Only(table.clone())), &chunks)
                .unwrap(),
            []
        );
        assert_eq!(world.block(at(0, 0, 0)), brick);
        world.fill(&fill(Over::Except(table)), &chunks).unwrap();
        assert_eq!(world.block(at(0, 0, 0)), dirt);
    }

    #[test]
    fn an_unknown_block_is_refused_and_nothing_is_written() {
        let (mut world, _) = world();
        let mut bigger = RegistryBuilder::new();
        let foreign = ["game:a", "game:b", "game:c", "game:d", "game:e"]
            .map(|name| bigger.register(name, GREY).unwrap())[4];
        let fill = any(ball(at(0, 0, 0), 3), foreign);
        assert_eq!(
            world.fill(&fill, &fill.chunks()),
            Err(WorldError::UnknownBlock(foreign))
        );
        assert_eq!(world.chunks().count(), 0);
        assert_eq!(world.version(), 0);
    }

    #[test]
    fn a_ball_of_the_largest_radius_overflows_nothing() {
        let shape = ball(at(i64::MIN, 0, i64::MAX), u32::MAX);
        let [near, far] = [at(i64::MIN, 0, i64::MAX).chunk(), at(0, 0, 0).chunk()];
        assert!(shape.touches(near) && shape.covers(near));
        assert!(!shape.touches(far) && !shape.covers(far));
        assert_eq!(shape.row(near.origin(), 0, 0), Some((0, 31)));
        assert_eq!(shape.row(far.origin(), 0, 0), None);
    }
}
