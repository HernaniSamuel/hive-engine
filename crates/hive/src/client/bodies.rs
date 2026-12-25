//! The debug view of collision boxes (ADR 0026): the boxes the latest tick
//! moved and the blocks that stopped them, outlined in the scene, where what is
//! in front hides them, and the `physics` settings group that turns it on.
//!
//! The window and `screenshot` get the boxes of a frame from
//! [`outline_boxes`], so the two draw the same.

use hive_diagnostics::{Settings, SettingsVisitor};
use hive_render::SceneBox;

use super::target::{outline, outline_block, target_box};
use crate::convert::api_pos;
use crate::world::MoveRecord;
use crate::{Frame, WorldState};

/// The color of a moved box, linear RGB (yellow, the M9 plan's).
const MOVED: [f32; 3] = [1.0, 0.8, 0.0];

/// The color of a block that stopped a box, linear RGB (red, the M9 plan's).
const CONTACT: [f32; 3] = [1.0, 0.0, 0.0];

/// The settings of the group `physics` of the debug panel.
///
/// Held by the app loop. Not part of `hive-physics`, since what it changes is
/// what is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct PhysicsSettings {
    /// Outline the boxes [`WorldState::move_box`] moved in the latest tick and the
    /// blocks that stopped them.
    pub(super) collision_boxes: bool,
}

impl Settings for PhysicsSettings {
    fn name(&self) -> &'static str {
        "physics"
    }

    fn visit(&mut self, visitor: &mut dyn SettingsVisitor) {
        visitor.toggle("collision boxes", &mut self.collision_boxes);
    }
}

/// Fills `boxes`, emptied first, with what `frame` outlines: with
/// [`PhysicsSettings::collision_boxes`] the boxes of the latest tick's moves,
/// each `alpha` of the way from where it started to where it ended, and the
/// blocks that stopped them; then, in every case, the box of the frame's
/// target ([`target_box`]).
///
/// `alpha` is the clock's, the one the game was presented with, so that a
/// camera interpolated the same way does not tremble against its box.
pub(super) fn outline_boxes(
    world: &WorldState,
    frame: &Frame,
    settings: PhysicsSettings,
    alpha: f32,
    boxes: &mut Vec<SceneBox>,
) {
    boxes.clear();
    if settings.collision_boxes {
        boxes.extend(world.moves().iter().map(|record| moved_box(record, alpha)));
        boxes.extend(
            world
                .contacts()
                .iter()
                .map(|&block| outline_block(api_pos(block), CONTACT)),
        );
    }
    boxes.extend(target_box(world, frame));
}

/// The outline of a moved box, `alpha` of the way along its move.
fn moved_box(record: &MoveRecord, alpha: f32) -> SceneBox {
    // The middle of the base: the box is centred on it in x and z only.
    let base = record.from.lerp(record.to, alpha);
    let half = record.size.x / 2.0;
    let depth = record.size.z / 2.0;
    outline(
        [base.x - half, base.y, base.z - depth],
        [base.x + half, base.y + record.size.y, base.z + depth],
        MOVED,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::Vec3;
    use crate::{BoxMove, Camera, Color, Target, WorldPos};
    use hive_jobs::Jobs;
    use hive_world::{BlockProperties, RegistryBuilder};

    const ON: PhysicsSettings = PhysicsSettings {
        collision_boxes: true,
    };

    /// A world with a floor block at the origin, on which one box has just
    /// been dropped from half a block up.
    fn world() -> WorldState {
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
            .set_block(WorldPos::new(0, 0, 0), crate::convert::api_block(stone))
            .unwrap();
        world.move_box(&BoxMove {
            position: Vec3::new(0.5, 1.5, 0.5),
            size: Vec3::new(0.5, 2.0, 0.25),
            motion: Vec3::new(0.0, -1.0, 0.0),
        });
        world
    }

    #[test]
    fn a_box_is_drawn_at_alpha_between_its_ends_and_its_contacts_in_red() {
        let world = world();
        // Filled with something first: the old boxes must go.
        let mut boxes = vec![outline([0.0; 3], [9.0; 3], [0.5; 3])];
        // From y = 1.5 to y = 1: a quarter of the way is 1.375.
        for (alpha, y) in [(0.0, 1.5), (0.25, 1.375), (1.0, 1.0)] {
            outline_boxes(&world, &Frame::default(), ON, alpha, &mut boxes);
            assert_eq!(
                boxes,
                [
                    outline([0.25, y, 0.375], [0.75, y + 2.0, 0.625], MOVED),
                    outline_block(WorldPos::new(0, 0, 0), CONTACT),
                ],
                "alpha {alpha}"
            );
        }
    }

    #[test]
    fn with_the_setting_off_only_the_target_is_drawn() {
        let world = world();
        let off = PhysicsSettings::default();
        assert!(!off.collision_boxes, "off by default");
        let mut boxes = Vec::new();
        outline_boxes(&world, &Frame::default(), off, 0.5, &mut boxes);
        assert_eq!(boxes, []);

        let frame = Frame {
            camera: Camera::look_at(Vec3::new(0.5, 0.5, 4.0), Vec3::splat(0.5)),
            target: Some(Target {
                reach: 8.0,
                color: Color {
                    r: 0.1,
                    g: 0.2,
                    b: 0.3,
                },
            }),
            ..Frame::default()
        };
        let target = outline_block(WorldPos::new(0, 0, 0), [0.1, 0.2, 0.3]);
        outline_boxes(&world, &frame, off, 0.5, &mut boxes);
        assert_eq!(boxes, [target]);
        // With it on, the target's box is the last, over the others.
        outline_boxes(&world, &frame, ON, 0.5, &mut boxes);
        assert_eq!(boxes.len(), 3);
        assert_eq!(boxes.last(), Some(&target));
    }
}
