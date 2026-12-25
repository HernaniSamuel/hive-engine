//! The outline of a [`Frame`]'s target (ADR 0022): the block in the middle of
//! the picture, found in the world each frame by the window and by
//! `screenshot`.

use hive_render::SceneBox;

use crate::{Frame, Ray, WorldPos, WorldState};

/// How far an outline stands off each face of what it is around, in blocks. Lines
/// cannot have a depth bias in WebGPU, so the box is made larger for its edges
/// to pass the depth test against the block's own faces (the M8 plan's value:
/// 2 mm, enough up to about 16 km from the origin).
const MARGIN: f32 = 0.002;

/// The box to outline for `frame`: around the first block that is not air along
/// the view of its camera, within the reach of its target.
///
/// `None` if the frame names no target, or the ray meets no block (see
/// [`WorldState::raycast`]). With the camera inside a block, that block is it.
pub(super) fn target_box(world: &WorldState, frame: &Frame) -> Option<SceneBox> {
    let target = frame.target?;
    let hit = world.raycast(&Ray {
        origin: frame.camera.position,
        direction: frame.camera.forward(),
        reach: target.reach,
    })?;
    let color = [target.color.r, target.color.g, target.color.b];
    Some(outline_block(hit.block, color))
}

/// The lines around the block at `pos`, in `color`.
pub(super) fn outline_block(pos: WorldPos, color: [f32; 3]) -> SceneBox {
    let block = [pos.x, pos.y, pos.z].map(|c| c as f32);
    outline(block, block.map(|c| c + 1.0), color)
}

/// The lines around the box from `min` to `max`, standing off it by
/// [`MARGIN`], in `color`.
pub(super) fn outline(min: [f32; 3], max: [f32; 3], color: [f32; 3]) -> SceneBox {
    SceneBox {
        min: min.map(|c| c - MARGIN),
        max: max.map(|c| c + MARGIN),
        color,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::Vec3;
    use crate::{Camera, Color, Target};
    use hive_jobs::Jobs;
    use hive_world::{BlockProperties, RegistryBuilder};

    /// A world with one block at `pos`.
    fn world(pos: WorldPos) -> WorldState {
        let mut builder = RegistryBuilder::new();
        let stone = builder
            .register(
                "test:stone",
                BlockProperties {
                    color: [0.5; 3],
                    opaque: true,
                    textures: None,
                },
            )
            .unwrap();
        let mut world = WorldState::new(builder.build(), &Jobs::inline());
        world
            .set_block(pos, crate::convert::api_block(stone))
            .unwrap();
        world
    }

    /// A frame looking from `position` at `at`, with a target of `reach`.
    fn frame(position: Vec3, at: Vec3, reach: f32) -> Frame {
        Frame {
            camera: Camera::look_at(position, at),
            target: Some(Target {
                reach,
                color: Color {
                    r: 0.1,
                    g: 0.2,
                    b: 0.3,
                },
            }),
            ..Frame::default()
        }
    }

    #[test]
    fn the_box_is_around_the_block_in_the_middle_of_the_picture() {
        let world = world(WorldPos::new(-3, 2, 7));
        let center = Vec3::new(-2.5, 2.5, 7.5);
        // Seen along -Z and along a slant, so the camera's rotation counts.
        for from in [Vec3::new(-2.5, 2.5, 12.0), Vec3::new(1.0, 5.0, 11.0)] {
            let found = target_box(&world, &frame(from, center, 8.0)).expect("in the middle");
            assert_eq!(
                found,
                SceneBox {
                    min: [-3.0 - MARGIN, 2.0 - MARGIN, 7.0 - MARGIN],
                    max: [-2.0 + MARGIN, 3.0 + MARGIN, 8.0 + MARGIN],
                    color: [0.1, 0.2, 0.3],
                },
                "from {from}"
            );
        }
        // Looking past it.
        let from = Vec3::new(-2.5, 2.5, 12.0);
        let beside = center + Vec3::new(1.5, 0.0, 0.0);
        assert_eq!(target_box(&world, &frame(from, beside, 8.0)), None);
    }

    #[test]
    fn there_is_no_box_beyond_the_reach_or_without_a_target() {
        let world = world(WorldPos::new(0, 0, 0));
        // The near face, z = 1, is 4 blocks away.
        let (from, at) = (Vec3::new(0.5, 0.5, 5.0), Vec3::splat(0.5));
        assert!(target_box(&world, &frame(from, at, 4.0)).is_some());
        assert_eq!(target_box(&world, &frame(from, at, 3.9)), None);
        let mut without = frame(from, at, 8.0);
        without.target = None;
        assert_eq!(target_box(&world, &without), None);
    }
}
