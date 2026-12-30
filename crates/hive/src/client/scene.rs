//! A game's [`Frame`] turned into what the renderer draws, under the client's
//! sky.

use hive_mesh::NO_TEXTURE;
use hive_render::{CubeInstance, Scene, SceneBox, SceneCamera, SceneChunk};

use super::sky::{CloudDrift, SkySettings};
use crate::Frame;

/// The renderer's [`Scene`] for `frame`: its clear color, camera, cubes and
/// crosshair, the world's `chunks` (from [`ChunkCache::scene_chunks`]), the
/// `boxes` to outline (from [`outline_boxes`]) and the sky and light that
/// `sky` says, its clouds where `clouds` has them.
///
/// [`outline_boxes`]: super::bodies::outline_boxes
///
/// [`ChunkCache::scene_chunks`]: super::chunks::ChunkCache::scene_chunks
///
/// The cubes are converted into `instances`, which is emptied first and keeps
/// its allocation, so a game that shows about the same number of cubes each
/// frame allocates once. The scene borrows it.
pub(super) fn scene_of<'a>(
    frame: &Frame,
    instances: &'a mut Vec<CubeInstance>,
    chunks: &'a [SceneChunk<'a>],
    boxes: &'a [SceneBox],
    (sky, clouds): (&SkySettings, &CloudDrift),
) -> Scene<'a> {
    instances.clear();
    instances.extend(frame.cubes.iter().map(|cube| CubeInstance {
        center: cube.center.to_array(),
        size: cube.size,
        color: [cube.color.r, cube.color.g, cube.color.b],
        // A game's loose cubes have no textures.
        textures: [NO_TEXTURE; 6],
    }));
    Scene {
        clear: [
            frame.clear_color.r,
            frame.clear_color.g,
            frame.clear_color.b,
        ],
        camera: SceneCamera {
            position: frame.camera.position,
            rotation: frame.camera.rotation,
            fov_y: frame.camera.fov_y,
        },
        light: sky.light(),
        sky: sky.scene_sky(clouds.cells()),
        cubes: instances,
        chunks,
        boxes,
        crosshair: frame.crosshair.map(|color| [color.r, color.g, color.b]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::{Quat, Vec3};
    use crate::{Camera, Color, Cube};
    use hive_render::SceneLight;

    /// [`super::scene_of`] with the sky of no game.
    fn scene_of<'a>(
        frame: &Frame,
        instances: &'a mut Vec<CubeInstance>,
        chunks: &'a [SceneChunk<'a>],
        boxes: &'a [SceneBox],
    ) -> Scene<'a> {
        let (sky, clouds) = (SkySettings::default(), CloudDrift::default());
        super::scene_of(frame, instances, chunks, boxes, (&sky, &clouds))
    }

    fn frame() -> Frame {
        Frame {
            clear_color: Color {
                r: 0.1,
                g: 0.2,
                b: 0.3,
            },
            camera: Camera {
                position: Vec3::new(1.0, 2.0, 3.0),
                rotation: Quat::from_rotation_y(0.5),
                fov_y: 1.25,
            },
            cubes: vec![Cube {
                center: Vec3::new(4.0, 5.0, 6.0),
                size: 2.0,
                color: Color {
                    r: 0.5,
                    g: 0.6,
                    b: 0.7,
                },
            }],
            target: None,
            crosshair: Some(Color {
                r: 0.8,
                g: 0.9,
                b: 1.0,
            }),
        }
    }

    #[test]
    fn every_field_of_the_frame_reaches_the_scene() {
        let frame = frame();
        let mut instances = Vec::new();
        let boxes = [SceneBox {
            min: [0.0; 3],
            max: [1.0; 3],
            color: [0.25; 3],
        }];
        let scene = scene_of(&frame, &mut instances, &[], &boxes);
        assert_eq!(scene.boxes, boxes);
        assert_eq!(scene.sky, None);
        assert_eq!(scene.light, SceneLight::default());
        assert_eq!(
            scene.crosshair.map(|c| c.map(f32::to_bits)),
            Some([0.8, 0.9, 1.0].map(f32::to_bits))
        );
        assert_eq!(
            scene.clear.map(f32::to_bits),
            [0.1, 0.2, 0.3].map(f32::to_bits)
        );
        assert_eq!(
            scene.camera,
            SceneCamera {
                position: Vec3::new(1.0, 2.0, 3.0),
                rotation: Quat::from_rotation_y(0.5),
                fov_y: 1.25,
            }
        );
        assert_eq!(
            scene.cubes,
            [CubeInstance {
                center: [4.0, 5.0, 6.0],
                size: 2.0,
                color: [0.5, 0.6, 0.7],
                textures: [NO_TEXTURE; 6],
            }]
        );
    }

    #[test]
    fn the_instances_are_replaced_not_appended_and_keep_their_capacity() {
        let frame = frame();
        let mut instances = Vec::new();
        scene_of(&frame, &mut instances, &[], &[]);
        scene_of(&frame, &mut instances, &[], &[]);
        assert_eq!(instances.len(), 1);
        let capacity = instances.capacity();
        assert!(
            scene_of(&Frame::default(), &mut instances, &[], &[])
                .cubes
                .is_empty()
        );
        assert!(instances.capacity() >= capacity);
    }
}
