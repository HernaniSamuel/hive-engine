//! The sandbox's trees (ADRs 0051 and 0052): oaks in the forest and, a few, in
//! the plains, pines in the tundra, on the mountains below the snow and in the
//! forest, and cacti in the desert. The engine places them and grows them whole
//! across the borders of chunks; the slider `sandbox:trees` (`terrain.rs`)
//! thins or thickens them all.
//!
//! It takes only the blocks from the rest of the game, so that it can become a
//! mod of its own. It names biomes of `biomes.rs`, which the engine warns of if
//! no module declares them. Like the biomes, the trees are declared in every
//! world, and a world of hills has no use for them.

use hive_api::{Crown, CrownShape, Growth, Setup, SetupError, TreeDef};

use super::Blocks;

/// Declares the three kinds of tree, over `blocks`.
///
/// The values are those of the M21 plan's table. A density is the places tried
/// in the ground of a chunk, 32 × 32 columns: the oaks of the forest are tried
/// 40 times and keep 5 blocks apart, so that they make a wood with room to walk
/// under, and a plain has one here and there.
///
/// # Errors
///
/// Those of [`Setup::tree`].
pub(super) fn declare(setup: &mut Setup, blocks: Blocks) -> Result<(), SetupError> {
    let grows = |biomes: &[(&str, f32)]| {
        biomes
            .iter()
            .map(|&(biome, density)| Growth {
                biome: biome.to_owned(),
                density,
            })
            .collect()
    };
    setup.tree(TreeDef {
        name: "sandbox:oak".to_owned(),
        trunk: blocks.wood,
        height: [7, 10],
        crown: Some(Crown {
            leaves: blocks.leaves,
            shape: CrownShape::Ball { radius: 3 },
        }),
        spacing: 5,
        on: vec![blocks.grass],
        grows: grows(&[("sandbox:forest", 40.0), ("sandbox:plains", 1.5)]),
    })?;
    setup.tree(TreeDef {
        name: "sandbox:pine".to_owned(),
        trunk: blocks.wood,
        height: [10, 15],
        crown: Some(Crown {
            leaves: blocks.needles,
            shape: CrownShape::Cone {
                radius: 3,
                height: 8,
            },
        }),
        spacing: 4,
        // Not on snow: they stop below the mountains' snow line.
        on: vec![blocks.grass, blocks.frost, blocks.stone],
        grows: grows(&[
            ("sandbox:tundra", 5.0),
            ("sandbox:mountains", 4.0),
            ("sandbox:forest", 4.0),
        ]),
    })?;
    setup.tree(TreeDef {
        name: "sandbox:cactus".to_owned(),
        trunk: blocks.cactus,
        height: [2, 4],
        crown: None,
        spacing: 6,
        on: vec![blocks.sand],
        grows: grows(&[("sandbox:desert", 2.0)]),
    })
}

#[cfg(test)]
mod tests {
    use hive::math::Vec2;
    use hive::{BlockId, Button, Runner, TickRate, WorldPos};

    use super::*;
    use crate::player::Body;
    use crate::terrain::tests::id_of;
    use crate::{Mode, Opening, Sandbox, WorldKind, create, options, terrain};

    /// The blocks only a tree puts in the world.
    fn tree_blocks(blocks: Blocks) -> [BlockId; 4] {
        [blocks.wood, blocks.leaves, blocks.needles, blocks.cactus]
    }

    /// A world of biomes flying at `view` (as the option of that name) at
    /// `distance` chunks, with `trees` set and everything loaded.
    fn loaded(view: &str, distance: &str, trees: Option<f32>) -> Runner<Sandbox> {
        let asked = options(WorldKind::Biomes, Opening::View)
            .with("view_distance", distance)
            .with("view", view);
        let mut r = Runner::new(create(&asked), TickRate::DEFAULT).unwrap();
        if let Some(trees) = trees {
            r.input_param(id_of(&r, "sandbox:trees"), trees);
        }
        r.step();
        r.finish_loading();
        r
    }

    fn block(r: &Runner<Sandbox>, x: i64, y: i64, z: i64) -> BlockId {
        r.world().block(WorldPos::new(x, y, z))
    }

    /// Presses and releases `button` within one tick, and runs it.
    fn tap(r: &mut Runner<Sandbox>, button: Button) {
        r.input_button(button, true, false);
        r.input_button(button, false, false);
        r.step();
    }

    /// The highest block of the column at `(x, z)` below y = 320, above the
    /// highest ground and tree, if any.
    fn top(r: &Runner<Sandbox>, x: i64, z: i64) -> Option<(i64, BlockId)> {
        (0..320)
            .rev()
            .map(|y| (y, block(r, x, y, z)))
            .find(|&(_, block)| block != BlockId::AIR)
    }

    /// Whether any column of the square of `half` blocks around `(x, z)` has
    /// `wanted` on top.
    fn on_top_of(r: &Runner<Sandbox>, x: i64, z: i64, half: i64, wanted: &[BlockId]) -> bool {
        (x - half..x + half).any(|x| {
            (z - half..z + half)
                .any(|z| top(r, x, z).is_some_and(|(_, block)| wanted.contains(&block)))
        })
    }

    /// Every world declares the three trees of the plan's table over blocks of
    /// this game, in biomes that the game declares.
    #[test]
    fn the_game_declares_three_trees() {
        for world in WorldKind::ALL {
            let mut setup = Setup::new(TickRate::DEFAULT);
            let mut game = Sandbox::new(world);
            hive::Game::init(&mut game, &mut setup).unwrap();
            let blocks = game.blocks.unwrap();
            let declared = setup.into_declarations();
            let got: Vec<_> = declared
                .trees
                .iter()
                .map(|tree| {
                    let grows: Vec<_> = tree
                        .grows
                        .iter()
                        .map(|g| (g.biome.as_str(), g.density))
                        .collect();
                    (
                        tree.name.as_str(),
                        (tree.trunk, tree.height, tree.spacing),
                        tree.crown.map(|c| (c.leaves, c.shape)),
                        tree.on.clone(),
                        grows,
                    )
                })
                .collect();
            let Blocks {
                grass,
                stone,
                sand,
                frost,
                wood,
                leaves,
                needles,
                cactus,
                ..
            } = blocks;
            assert_eq!(
                got,
                [
                    (
                        "sandbox:oak",
                        (wood, [7, 10], 5),
                        Some((leaves, CrownShape::Ball { radius: 3 })),
                        vec![grass],
                        vec![("sandbox:forest", 40.0), ("sandbox:plains", 1.5)],
                    ),
                    (
                        "sandbox:pine",
                        (wood, [10, 15], 4),
                        Some((
                            needles,
                            CrownShape::Cone {
                                radius: 3,
                                height: 8
                            }
                        )),
                        vec![grass, frost, stone],
                        vec![
                            ("sandbox:tundra", 5.0),
                            ("sandbox:mountains", 4.0),
                            ("sandbox:forest", 4.0)
                        ],
                    ),
                    (
                        "sandbox:cactus",
                        (cactus, [2, 4], 6),
                        None,
                        vec![sand],
                        vec![("sandbox:desert", 2.0)],
                    ),
                ],
                "{world:?}"
            );
            let biomes: Vec<_> = declared.biomes.iter().map(|b| b.name.as_str()).collect();
            for tree in &declared.trees {
                for grows in &tree.grows {
                    assert!(biomes.contains(&grows.biome.as_str()), "{}", grows.biome);
                }
            }
        }
    }

    /// Each kind of tree stands within the view distance of the start's
    /// default, 384 blocks across the ground: oaks and pines in the forest to
    /// its west, pines on the mountain and cacti in the desert beyond it.
    #[test]
    fn each_kind_of_tree_is_found_near_the_start() {
        /// Picks the block that says the kind.
        type Kind = fn(Blocks) -> BlockId;
        let start = terrain::BIOMES_START.position;
        let places: [(i64, i64, Kind); 3] = [
            (-200, 80, |b| b.leaves),
            (-200, 80, |b| b.needles),
            (CACTUS_PLACE.0, CACTUS_PLACE.1, |b| b.cactus),
        ];
        for (x, z, kind) in places {
            assert!(Vec2::new(x as f32 - start.x, z as f32 - start.z).length() < 384.0);
            let r = loaded(&format!("{x},140,{z},0,0"), "4", None);
            let blocks = r.simulation().game().blocks.unwrap();
            assert!(on_top_of(&r, x, z, 48, &[kind(blocks)]), "at {x}, {z}");
        }
    }

    /// A place of the desert with cacti, with the default seed.
    const CACTUS_PLACE: (i64, i64) = (-20, 320);

    /// No tree stands on the columns the body covers when the window lands the
    /// player at the start, nor hangs over them.
    #[test]
    fn the_start_has_no_tree_on_it() {
        let start = terrain::BIOMES_START.position;
        let r = loaded(&format!("{},140,{},0,0", start.x, start.z), "4", None);
        let blocks = r.simulation().game().blocks.unwrap();
        for (x, z) in [(-101, 79), (-101, 80), (-100, 79), (-100, 80)] {
            for y in 0..320 {
                assert!(
                    !tree_blocks(blocks).contains(&block(&r, x, y, z)),
                    "{x}, {y}, {z}"
                );
            }
        }
    }

    /// An oak of the forest whose row of columns two from the trunk, four
    /// either side, is flat and clear up to the crown: the trunk's column and
    /// the height of the ground.
    fn oak_on_flat_ground(r: &Runner<Sandbox>, blocks: Blocks) -> (i64, i64, i64) {
        let flat = |x: i64, z: i64, ground: i64| {
            [blocks.grass, blocks.dirt].contains(&block(r, x, ground, z))
                && (1..=3).all(|up| block(r, x, ground + up, z) == BlockId::AIR)
        };
        for x in -230..-170 {
            for z in 50..110 {
                // The ground under an oak is the block under its lowest wood.
                let Some(ground) = (60..100).find(|&y| block(r, x, y + 1, z) == blocks.wood) else {
                    continue;
                };
                let leaves_over =
                    (ground + 4..ground + 12).any(|y| block(r, x, y, z + 2) == blocks.leaves);
                if leaves_over && (-4..=4).all(|dx| flat(x + dx, z + 2, ground)) {
                    return (x, z, ground);
                }
            }
        }
        panic!("no oak on flat ground");
    }

    /// A body walks under the crown of an oak, on the ground, without being
    /// stopped or lifted.
    #[test]
    fn a_player_walks_under_an_oak() {
        let r = loaded("-200,100,80,0,0", "4", None);
        let blocks = r.simulation().game().blocks.unwrap();
        let (x, z, ground) = oak_on_flat_ground(&r, blocks);
        // Looking +X, over the row two columns from the trunk, the eyes of a
        // body standing on it.
        let eyes = Body::at(hive::math::Vec3::new(
            x as f32 - 3.5,
            (ground + 1) as f32,
            z as f32 + 2.5,
        ))
        .eyes();
        let view = format!(
            "{},{},{},{},0",
            eyes.x,
            eyes.y,
            eyes.z,
            -std::f32::consts::FRAC_PI_2
        );
        let mut r = loaded(&view, "4", None);
        tap(&mut r, Button::G);
        for _ in 0..3 {
            r.step();
        }
        let game = r.simulation().game();
        assert_eq!(game.mode, Mode::Walking);
        assert!(game.body.unwrap().on_ground);
        r.input_button(Button::W, true, false);
        let mut under_leaves = false;
        for _ in 0..45 {
            r.step();
            let body = r.simulation().game().body.unwrap();
            assert_eq!(body.position.y.to_bits(), ((ground + 1) as f32).to_bits());
            let at = body.position.floor().as_i64vec3();
            under_leaves |= at.x == x
                && (at.y + 1..at.y + 12).any(|y| block(&r, at.x, y, at.z) == blocks.leaves);
            if at.x >= x + 3 {
                break;
            }
        }
        assert!(
            under_leaves,
            "never under the leaves of the oak at {x}, {z}"
        );
        assert!(r.simulation().game().body.unwrap().position.x >= (x + 3) as f32);
    }

    /// At 0 the slider leaves no tree, and at 1 the same place has them.
    #[test]
    fn the_slider_at_zero_leaves_no_tree() {
        let mut r = loaded("-200,140,80,0,0", "4", None);
        let blocks = r.simulation().game().blocks.unwrap();
        let trees = tree_blocks(blocks);
        assert!(on_top_of(&r, -200, 80, 48, &trees));
        r.input_param(id_of(&r, "sandbox:trees"), 0.0);
        r.step();
        r.finish_loading();
        assert!(!on_top_of(&r, -200, 80, 96, &trees));
        // The ground is still there.
        assert!(on_top_of(&r, -200, 80, 48, &[blocks.grass]));
    }
}
