//! The walk of a ray from block to block (Amanatides and Woo, "A fast voxel
//! traversal algorithm for ray tracing", 1987).

use glam::Vec3;
use hive_world::{BlockId, Chunk, ChunkPos, World, WorldPos};

/// The longest reach walked, in blocks: a mistaken reach (infinite, or a
/// distance in the wrong unit) cannot stall a tick. A ray of this length
/// crosses at most 1024·√3 + 3 blocks, about 1777.
const MAX_REACH: f64 = 1024.0;

/// A half line through the world, in blocks, up to a length.
///
/// A block holds the points from its [`WorldPos`] up to, not including, one
/// more on each axis. So a ray whose origin lies on the plane between two
/// blocks starts in the one on the positive side.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ray {
    /// Where the ray starts, in world coordinates.
    pub origin: Vec3,
    /// Where it goes. Only the direction matters, not the length.
    pub direction: Vec3,
    /// How far it goes, in blocks, at most 1024: a longer reach is cut to it.
    pub reach: f32,
}

/// The first block a [`Ray`] meets.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RayHit {
    /// The block hit: one that is not air.
    pub block: WorldPos,
    /// The block the ray crossed just before, which shares a face with
    /// [`block`](Self::block): where a block placed against it goes. `None` if
    /// the ray starts inside `block`.
    pub before: Option<WorldPos>,
    /// How far along the ray `block` begins, in blocks; 0 if the ray starts
    /// inside it.
    pub distance: f32,
}

/// The first block of `world` that is not air along `ray`, or `None`.
///
/// `loaded` says whether the chunk at a position is there to be read. The ray
/// ends, with no hit, at the first chunk it enters that is not: what is behind
/// is unknown. `loaded` is asked once for each chunk the ray enters. A missing
/// chunk that is loaded is air.
///
/// A block met at exactly [`Ray::reach`] counts. Where the ray crosses an edge
/// or a corner, it goes through the blocks one face at a time: x before y
/// before z when the computed distances to the planes are equal, as they are on
/// an axis-aligned or equal-component diagonal from such a point. Otherwise
/// rounding may put one a hair before another and decides the order, the same
/// way on every platform. It ends at the edge of the world, the last `i64`
/// block.
///
/// There is no hit, too, for a ray that names none: a direction that is zero
/// or not finite, an origin that is not finite or outside the `i64` blocks, or
/// a reach that is NaN or negative.
pub fn raycast(world: &World, loaded: impl Fn(ChunkPos) -> bool, ray: &Ray) -> Option<RayHit> {
    let mut walk = Walk::new(ray)?;
    let reach = f64::from(ray.reach).min(MAX_REACH);
    // The chunk the walk is in, so that it is looked up once, not per block.
    let mut current: Option<(ChunkPos, Option<&Chunk>)> = None;
    let mut before = None;
    let mut distance = 0.0;
    loop {
        let [x, y, z] = walk.block;
        let block = WorldPos::new(x, y, z);
        let pos = block.chunk();
        let chunk = match current {
            Some((at, chunk)) if at == pos => chunk,
            _ => {
                if !loaded(pos) {
                    return None;
                }
                let chunk = world.chunk(pos);
                current = Some((pos, chunk));
                chunk
            }
        };
        if chunk.is_some_and(|chunk| chunk.get(block.local()) != BlockId::AIR) {
            return Some(RayHit {
                block,
                before,
                distance: distance as f32,
            });
        }
        distance = walk.step(reach)?;
        before = Some(block);
    }
}

/// −2^63 and 2^63 as `f64`, exactly: the origins a walk accepts are from the
/// first up to, not including, the second. `i64::MAX` has no `f64` of its own
/// and rounds up to 2^63, so the upper bound must be strict.
const FIRST_BLOCK: f64 = i64::MIN as f64;
const PAST_LAST_BLOCK: f64 = -(i64::MIN as f64);

/// Where the walk is and, per axis, how far along the ray it next leaves it.
struct Walk {
    /// The block the walk is in.
    block: [i64; 3],
    /// −1, 0 or 1: what entering the next block adds on each axis.
    step: [i64; 3],
    /// The distance along the ray to the next plane of each axis; infinite on
    /// an axis the ray does not move on.
    next: [f64; 3],
    /// The distance along the ray between two planes of an axis.
    between: [f64; 3],
}

impl Walk {
    /// The walk at the origin of `ray`, or `None` for a ray [`raycast`]
    /// refuses.
    fn new(ray: &Ray) -> Option<Self> {
        // NaN fails the comparison, so it is refused with the negative ones.
        if !(ray.reach >= 0.0 && ray.origin.is_finite() && ray.direction.is_finite()) {
            return None;
        }
        // Not glam's `length`: its bits differ by target (ADR 0010). The
        // square of any finite `f32` is finite and not zero in `f64`.
        let [dx, dy, dz] = ray.direction.to_array().map(f64::from);
        let length = (dx * dx + dy * dy + dz * dz).sqrt();
        if length == 0.0 {
            return None;
        }
        let origin = ray.origin.to_array().map(f64::from);
        let mut walk = Self {
            block: [0; 3],
            step: [0; 3],
            next: [f64::INFINITY; 3],
            between: [f64::INFINITY; 3],
        };
        for (axis, d) in [dx, dy, dz].into_iter().enumerate() {
            let floor = origin[axis].floor();
            if !(FIRST_BLOCK..PAST_LAST_BLOCK).contains(&floor) {
                return None;
            }
            walk.block[axis] = floor as i64;
            if d == 0.0 {
                continue;
            }
            // Of a unit direction, so that distances are in blocks.
            let along = (d / length).abs();
            let to_plane = if d > 0.0 {
                walk.step[axis] = 1;
                // On a plane the next one is a whole block away. Said here
                // because `floor + 1.0` is `floor` itself beyond 2^53.
                if origin[axis] - floor == 0.0 {
                    1.0
                } else {
                    floor + 1.0 - origin[axis]
                }
            } else {
                walk.step[axis] = -1;
                origin[axis] - floor
            };
            walk.next[axis] = to_plane / along;
            walk.between[axis] = 1.0 / along;
        }
        Some(walk)
    }

    /// Enters the next block and gives the distance to it, or `None` if it is
    /// beyond `reach` or outside the world.
    fn step(&mut self, reach: f64) -> Option<f64> {
        // The nearest plane; strictly less, so equal distances go to the earlier
        // axis.
        let mut axis = 0;
        for other in 1..3 {
            if self.next[other] < self.next[axis] {
                axis = other;
            }
        }
        let distance = self.next[axis];
        if distance > reach {
            return None;
        }
        self.block[axis] = self.block[axis].checked_add(self.step[axis])?;
        self.next[axis] += self.between[axis];
        Some(distance)
    }
}
