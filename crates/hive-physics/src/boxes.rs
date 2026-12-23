//! An upright box moved through the blocks, one axis at a time (ADR 0026).
//!
//! The edges of a box are computed in `f64` from its `f32` position and size,
//! by one function, so that "overlaps a block" means one thing everywhere. A
//! stopped box takes the `f32` position nearest the block that is not inside
//! it, so there is no gap or tolerance to choose.

use glam::Vec3;
use hive_world::{BlockId, Chunk, ChunkPos, World, WorldPos};

/// The farthest a position may be from the origin on each axis: 2^45 blocks,
/// where `f64` steps by 2^-7, so that the two edges of the thinnest box are
/// still distinct (ADR 0026).
const MAX_POSITION: f32 = 35_184_372_088_832.0;

/// The smallest and largest extent of a box on an axis, in blocks: the
/// smallest is well above the `f64` spacing at [`MAX_POSITION`], and the
/// largest bounds the blocks a move reads in each layer to 17 × 17.
const MIN_SIZE: f32 = 0.0625;
const MAX_SIZE: f32 = 16.0;

/// The longest motion on an axis, in blocks: a mistaken one (a speed in the
/// wrong unit) cannot stall a tick. The same length as a ray's longest reach.
const MAX_MOTION: f64 = 1024.0;

/// The index of the vertical axis, the only one whose position is not the
/// middle of the box.
const Y: usize = 1;

/// A move of an upright box: where it is, how large, and how far to move it.
///
/// The box holds the space between its edges. Touching a block is not
/// overlapping it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoxMove {
    /// The middle of the base of the box, in world coordinates, each axis
    /// within ±2^45.
    pub position: Vec3,
    /// The full extents of the box, in blocks, each from 1/16 to 16.
    pub size: Vec3,
    /// How far to move it. Each axis is cut to ±1024.
    pub motion: Vec3,
}

/// Where a [`BoxMove`] ended.
#[derive(Debug, Clone, Copy, PartialEq)]
// One flag per axis and one for the ground, as ADR 0026 gives the result.
#[allow(clippy::struct_excessive_bools)]
pub struct Moved {
    /// The middle of the base of the box after the move; as given if the box
    /// did not [start](Self::start) free.
    pub position: Vec3,
    /// A block, or a chunk that is not loaded, stopped the box on x.
    pub stopped_x: bool,
    /// The same on y: a floor or a ceiling.
    pub stopped_y: bool,
    /// The same on z.
    pub stopped_z: bool,
    /// The box stands on a block: the motion was not upwards, its base is
    /// exactly on top of a block and not on a chunk that is not loaded alone.
    pub on_ground: bool,
    /// How the box was before moving. Only a [`MoveStart::Free`] box moves.
    pub start: MoveStart,
}

/// How a box was where a [`BoxMove`] found it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveStart {
    /// It overlapped no block and only loaded chunks: it moved.
    Free,
    /// It overlapped a block that is not air.
    InsideBlock,
    /// It overlapped a chunk that is not loaded, whatever else it overlapped.
    NotLoaded,
    /// The position, size or motion was not finite, or the position or size
    /// was out of range.
    Invalid,
}

/// Moves a box through `world`: first along y, then x, then z, each through
/// every block it enters, stopping against the first that is not air. A box
/// stopped on one axis keeps moving on the others, so it slides along walls,
/// and a box that starts free always ends free (ADR 0026).
///
/// `loaded` says whether the chunk at a position is there to be read; one that
/// is not stops a box like a block, but is not ground. A missing chunk that is
/// loaded is air.
///
/// The blocks that stopped the box are appended to `contacts`, which is not
/// cleared: all those, not air, of the layer that stopped each axis.
///
/// A box that does not start free does not move, and says why in
/// [`Moved::start`].
pub fn move_box(
    world: &World,
    loaded: impl Fn(ChunkPos) -> bool,
    request: &BoxMove,
    contacts: &mut Vec<WorldPos>,
) -> Moved {
    let mut moved = Moved {
        position: request.position,
        stopped_x: false,
        stopped_y: false,
        stopped_z: false,
        on_ground: false,
        start: MoveStart::Invalid,
    };
    if !is_valid(request) {
        return moved;
    }
    let mut blocks = Blocks {
        world,
        loaded,
        current: None,
    };
    let mut position = request.position.to_array();
    let size = request.size.to_array();
    moved.start = start(&mut blocks, position, size);
    if moved.start != MoveStart::Free {
        return moved;
    }

    let motion = request
        .motion
        .to_array()
        .map(|m| f64::from(m).clamp(-MAX_MOTION, MAX_MOTION));
    let mut stopped = [false; 3];
    // Vertical first, so that a box walking on a floor is moved along it.
    for axis in [Y, 0, 2] {
        stopped[axis] = sweep(
            &mut blocks,
            &mut position,
            size,
            axis,
            motion[axis],
            contacts,
        );
    }
    [moved.stopped_x, moved.stopped_y, moved.stopped_z] = stopped;
    moved.on_ground = request.motion.y <= 0.0 && on_ground(&mut blocks, position, size);
    moved.position = Vec3::from_array(position);
    moved
}

/// Whether `request` is finite and within the limits of [`BoxMove`].
fn is_valid(request: &BoxMove) -> bool {
    request.position.is_finite()
        && request.size.is_finite()
        && request.motion.is_finite()
        && request
            .position
            .to_array()
            .iter()
            .all(|p| p.abs() <= MAX_POSITION)
        && request
            .size
            .to_array()
            .iter()
            .all(|s| (MIN_SIZE..=MAX_SIZE).contains(s))
}

/// What a box finds in a block.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Cell {
    Air,
    Solid,
    /// In a chunk that is not loaded.
    Unknown,
}

/// What the world has to read at a chunk position.
#[derive(Clone, Copy)]
enum Read<'a> {
    NotLoaded,
    /// `None` for a loaded chunk the world does not hold, which is air.
    Loaded(Option<&'a Chunk>),
}

/// The blocks of a world, keeping the chunk last looked up, since a box reads
/// neighbouring blocks.
struct Blocks<'a, F> {
    world: &'a World,
    loaded: F,
    /// The chunk last asked about.
    current: Option<(ChunkPos, Read<'a>)>,
}

impl<F: Fn(ChunkPos) -> bool> Blocks<'_, F> {
    fn cell(&mut self, [x, y, z]: [i64; 3]) -> Cell {
        let block = WorldPos::new(x, y, z);
        let pos = block.chunk();
        let chunk = match self.current {
            Some((at, chunk)) if at == pos => chunk,
            _ => {
                let chunk = if (self.loaded)(pos) {
                    Read::Loaded(self.world.chunk(pos))
                } else {
                    Read::NotLoaded
                };
                self.current = Some((pos, chunk));
                chunk
            }
        };
        match chunk {
            Read::NotLoaded => Cell::Unknown,
            Read::Loaded(Some(chunk)) if chunk.get(block.local()) != BlockId::AIR => Cell::Solid,
            Read::Loaded(_) => Cell::Air,
        }
    }
}

/// The two edges of a box on `axis`, given its position and size there. The
/// position is the middle of the box on x and z and its bottom on y.
///
/// Widened to `f64` before any arithmetic, which within the limits of
/// [`BoxMove`] keeps the two apart.
fn edges(axis: usize, position: f32, size: f32) -> (f64, f64) {
    let (position, size) = (f64::from(position), f64::from(size));
    if axis == Y {
        (position, position + size)
    } else {
        (position - size / 2.0, position + size / 2.0)
    }
}

/// The first and last block a box overlaps on `axis`. A box that only touches
/// a plane between blocks does not overlap what is beyond it.
fn span(axis: usize, position: f32, size: f32) -> (i64, i64) {
    let (low, high) = edges(axis, position, size);
    (low.floor() as i64, high.ceil() as i64 - 1)
}

/// How a valid box is before it moves.
fn start<F: Fn(ChunkPos) -> bool>(
    blocks: &mut Blocks<'_, F>,
    position: [f32; 3],
    size: [f32; 3],
) -> MoveStart {
    let [x, y, z] = [0, 1, 2].map(|axis| span(axis, position[axis], size[axis]));
    let mut found = MoveStart::Free;
    for y in y.0..=y.1 {
        for z in z.0..=z.1 {
            for x in x.0..=x.1 {
                match blocks.cell([x, y, z]) {
                    Cell::Air => {}
                    Cell::Solid => found = MoveStart::InsideBlock,
                    // Wins over a block: the rest of the box is unknown.
                    Cell::Unknown => return MoveStart::NotLoaded,
                }
            }
        }
    }
    found
}

/// Moves a free box along one axis, as far as `motion` or the first layer of
/// blocks that stops it, whose blocks go to `contacts`. Says whether it was
/// stopped.
// The positions compared are `f32` values that are either the same or not.
#[allow(clippy::float_cmp)]
fn sweep<F: Fn(ChunkPos) -> bool>(
    blocks: &mut Blocks<'_, F>,
    position: &mut [f32; 3],
    size: [f32; 3],
    axis: usize,
    motion: f64,
    contacts: &mut Vec<WorldPos>,
) -> bool {
    let from = position[axis];
    // Rounded to the nearest `f32`. Too small a motion for the spacing of
    // `f32` here does nothing (ADR 0026).
    let to = (f64::from(from) + motion) as f32;
    if to == from {
        return false;
    }
    let up = to > from;
    let (low, high) = edges(axis, from, size[axis]);
    let (to_low, to_high) = edges(axis, to, size[axis]);
    // The layers the leading edge enters, nearest first.
    let (mut layer, last, step) = if up {
        (high.ceil() as i64, to_high.ceil() as i64 - 1, 1)
    } else {
        (low.floor() as i64 - 1, to_low.floor() as i64, -1)
    };
    let others = [(axis + 1) % 3, (axis + 2) % 3];
    let [first, second] = others.map(|other| span(other, position[other], size[other]));
    // `step` is ±1, so this is "not yet past `last`" in either direction.
    while (last - layer) * step >= 0 {
        let mut blocked = false;
        for i in first.0..=first.1 {
            for j in second.0..=second.1 {
                let mut block = [0; 3];
                block[axis] = layer;
                block[others[0]] = i;
                block[others[1]] = j;
                match blocks.cell(block) {
                    Cell::Air => {}
                    Cell::Solid => {
                        blocked = true;
                        let [x, y, z] = block;
                        contacts.push(WorldPos::new(x, y, z));
                    }
                    Cell::Unknown => blocked = true,
                }
            }
        }
        if blocked {
            position[axis] = against(axis, from, size[axis], layer, up);
            return true;
        }
        layer += step;
    }
    position[axis] = to;
    false
}

/// The position of a box stopped by `layer`: the `f32` nearest its near plane
/// that leaves the box outside it, and never behind `from`, where it was.
// The positions compared are `f32` values that are either the same or not.
#[allow(clippy::float_cmp)]
fn against(axis: usize, from: f32, size: f32, layer: i64, up: bool) -> f32 {
    let plane = (if up { layer } else { layer + 1 }) as f64;
    // Where the edges are from a position of 0.
    let (low, high) = edges(axis, 0.0, size);
    let nearest = (plane - if up { high } else { low }) as f32;
    let mut position = if up {
        nearest.max(from)
    } else {
        nearest.min(from)
    };
    // Rounding to `f32` may have gone past the plane.
    while position != from {
        let (low, high) = edges(axis, position, size);
        if up && high > plane {
            position = position.next_down();
        } else if !up && low < plane {
            position = position.next_up();
        } else {
            break;
        }
    }
    position
}

/// Whether the base of a box is on the top face of a block.
fn on_ground<F: Fn(ChunkPos) -> bool>(
    blocks: &mut Blocks<'_, F>,
    position: [f32; 3],
    size: [f32; 3],
) -> bool {
    let (bottom, _) = edges(Y, position[Y], size[Y]);
    if bottom - bottom.floor() != 0.0 {
        return false;
    }
    let below = bottom as i64 - 1;
    let [x, z] = [0, 2].map(|axis| span(axis, position[axis], size[axis]));
    (z.0..=z.1).any(|z| (x.0..=x.1).any(|x| blocks.cell([x, below, z]) == Cell::Solid))
}
