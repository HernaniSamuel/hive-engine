//! Between the types of the Game API (`hive-api`) and those of the engine
//! crates (ADR 0035). What comes from a game is checked here: an id is a number
//! a game may have made up, so it becomes an engine id only if the registry has
//! it.
//!
//! Both types of each pair are of other crates, so these are functions, not
//! `From`.

use std::collections::{BTreeMap, BTreeSet};

use hive_api::{
    BiomeDef, BiomeId, BiomeLayout, BlockDef, BlockId, BlockTextures, BoxMove, ChunkGround,
    ChunkPos, Color, Crown, CrownShape, Fill, FillError, Ground, HighGround, KnownNames, Land,
    MAX_FILL_RADIUS, MoveStart, Moved, Over, Ray, RayHit, SeaDef, SetupError, Shape, StreamError,
    TerrainDef, TextureDef, TreeDef, WorldGenDef, WorldPos,
};
use hive_persistence::SaveError;
use hive_world::{BlockProperties, BlockRegistry, RegistryBuilder, RegistryError};

use crate::stages::{Terrain, WorldStages};

/// The engine's position of the same block.
pub(crate) fn engine_pos(pos: WorldPos) -> hive_world::WorldPos {
    hive_world::WorldPos::new(pos.x, pos.y, pos.z)
}

/// The API's position of the same block.
pub(crate) fn api_pos(pos: hive_world::WorldPos) -> WorldPos {
    WorldPos::new(pos.x, pos.y, pos.z)
}

/// The API's position of the same chunk.
pub(crate) fn api_chunk(pos: hive_world::ChunkPos) -> ChunkPos {
    ChunkPos::new(pos.x(), pos.y(), pos.z()).expect("both have the same limits")
}

/// The API's ground of the same block column.
pub(crate) fn api_ground(ground: hive_worldgen::Ground) -> Ground {
    let hive_worldgen::Ground {
        height,
        biome,
        water,
        surface,
    } = ground;
    Ground {
        height,
        // At most 256 biomes, in the order of their names on both sides.
        biome: biome.map(|index| BiomeId::new(index as u16)),
        water,
        surface: api_block(surface),
    }
}

/// The API's ground of the same chunk column, worked out whole.
pub(crate) fn api_chunk_ground(ground: &hive_worldgen::ChunkGround) -> ChunkGround {
    ChunkGround::new(|x, z| api_ground(ground.at(x, z)))
}

/// The API's id of the same block.
pub(crate) fn api_block(id: hive_world::BlockId) -> BlockId {
    // An engine id is below the registry's length, at most 65 536.
    BlockId::new(id.index() as u16)
}

/// The id in `registry` of the block a game names, or `id` back if it has none.
pub(crate) fn engine_block(
    registry: &BlockRegistry,
    id: BlockId,
) -> Result<hive_world::BlockId, BlockId> {
    registry.id_at(id.index()).ok_or(id)
}

/// The engine's order for `fill`, or why it is refused: a block that
/// `registry` does not have, the one to write first, then those of `over`, or
/// else a shape above the limit.
pub(crate) fn engine_fill(
    registry: &BlockRegistry,
    fill: &Fill,
) -> Result<hive_world::Fill, FillError> {
    let block = engine_block(registry, fill.block).map_err(FillError::UnknownBlock)?;
    // A table by id, so that each block written costs one lookup.
    let table = |blocks: &[BlockId]| {
        let mut table = vec![false; registry.len()];
        for &id in blocks {
            let id = engine_block(registry, id).map_err(FillError::UnknownBlock)?;
            table[id.index()] = true;
        }
        Ok(table)
    };
    let over = match &fill.over {
        Over::Any => hive_world::Over::Any,
        Over::Only(blocks) => hive_world::Over::Only(table(blocks)?),
        Over::Except(blocks) => hive_world::Over::Except(table(blocks)?),
    };
    let shape = match fill.shape {
        Shape::Box { from, to } => {
            // Between two blocks of one side, one less than its length.
            let span = u64::from(2 * MAX_FILL_RADIUS);
            let spans = [(from.x, to.x), (from.y, to.y), (from.z, to.z)];
            if spans.iter().any(|&(a, b)| a.abs_diff(b) > span) {
                return Err(FillError::TooLarge);
            }
            hive_world::Shape::Box {
                from: engine_pos(from),
                to: engine_pos(to),
            }
        }
        Shape::Ball { center, radius } => {
            if radius > MAX_FILL_RADIUS {
                return Err(FillError::TooLarge);
            }
            hive_world::Shape::Ball {
                center: engine_pos(center),
                radius,
            }
        }
    };
    Ok(hive_world::Fill { shape, block, over })
}

/// The biomes a game declared, as the engine holds them.
#[derive(Debug)]
pub(crate) struct WorldBiomes {
    /// Sorted by name.
    pub(crate) biomes: hive_worldgen::Biomes,
    /// The colors of the debug map, in the order of `biomes`.
    // Only the client (feature `client`) reads them outside the tests.
    #[cfg_attr(not(feature = "client"), allow(dead_code))]
    pub(crate) colors: Vec<Color>,
    /// The trees of those biomes, sorted by name.
    pub(crate) trees: hive_worldgen::Trees,
}

/// The engine's land of the blocks a game names, or the first of them
/// (surface, soil, rock) that `registry` does not have.
fn engine_terrain(
    registry: &BlockRegistry,
    def: &TerrainDef,
) -> Result<hive_worldgen::TerrainDef, BlockId> {
    // Taken apart whole, so that a new setting does not compile until it is
    // passed on.
    let TerrainDef {
        base_height,
        amplitude,
        wavelength,
        octaves,
        roughness,
        soil_depth,
        surface,
        soil,
        rock,
    } = *def;
    Ok(hive_worldgen::TerrainDef {
        base_height,
        amplitude,
        wavelength,
        octaves,
        roughness,
        soil_depth,
        surface: engine_block(registry, surface)?,
        soil: engine_block(registry, soil)?,
        rock: engine_block(registry, rock)?,
    })
}

/// The engine's biomes of those declared, with the `trees` that grow in them,
/// or `None` if there are no biomes, where no tree can grow.
///
/// # Panics
///
/// If a list is one a [`hive_api::Setup`] would refuse, or names a block
/// `registry` does not have: what comes from a game has been through one with
/// these blocks.
pub(crate) fn engine_biomes(
    registry: &BlockRegistry,
    declared: &[BiomeDef],
    trees: &[TreeDef],
) -> Option<WorldBiomes> {
    const CHECKED: &str = "a biome's blocks were checked as it was declared";
    if declared.is_empty() {
        return None;
    }
    // `Biomes::new` sorts by name too, so the colors are in its order.
    let mut sorted: Vec<&BiomeDef> = declared.iter().collect();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    let colors = sorted.iter().map(|biome| biome.color).collect();
    let biomes = sorted
        .iter()
        .map(|biome| hive_worldgen::Biome {
            name: biome.name.clone(),
            temperature: biome.climate.temperature,
            humidity: biome.climate.humidity,
            land: engine_terrain(registry, &biome.land).expect(CHECKED),
            high: biome.high.map(
                |HighGround {
                     from,
                     surface,
                     soil,
                 }| hive_worldgen::HighGround {
                    from,
                    surface: engine_block(registry, surface).expect(CHECKED),
                    soil: engine_block(registry, soil).expect(CHECKED),
                },
            ),
        })
        .collect();
    let biomes = hive_worldgen::Biomes::new(biomes);
    // After the biomes, since a tree's biomes that they lack are left out.
    let trees = engine_trees(registry, trees, &biomes);
    Some(WorldBiomes {
        biomes,
        colors,
        trees,
    })
}

/// The engine's trees of those declared.
fn engine_trees(
    registry: &BlockRegistry,
    declared: &[TreeDef],
    biomes: &hive_worldgen::Biomes,
) -> hive_worldgen::Trees {
    let block = |id: BlockId| {
        engine_block(registry, id).expect("a tree's blocks were checked as it was declared")
    };
    let trees = declared
        .iter()
        .map(|tree| {
            // Taken apart whole, so that a new setting does not compile until
            // it is passed on.
            let TreeDef {
                name,
                trunk,
                height,
                crown,
                spacing,
                on,
                grows,
            } = tree;
            hive_worldgen::Tree {
                name: name.clone(),
                trunk: block(*trunk),
                height: *height,
                crown: crown.map(|Crown { leaves, shape }| hive_worldgen::Crown {
                    leaves: block(leaves),
                    shape: match shape {
                        CrownShape::Ball { radius } => hive_worldgen::CrownShape::Ball { radius },
                        CrownShape::Cone { radius, height } => {
                            hive_worldgen::CrownShape::Cone { radius, height }
                        }
                    },
                }),
                spacing: *spacing,
                on: on.iter().map(|&id| block(id)).collect(),
                grows: grows
                    .iter()
                    .map(|growth| (growth.biome.clone(), growth.density))
                    .collect(),
            }
        })
        .collect();
    hive_worldgen::Trees::new(trees, biomes)
}

/// Each biome a tree grows in that is not among `biomes`, after the tree's
/// name: what [`engine_biomes`] leaves out without a word (ADR 0052).
// A build without the client has no log to warn in.
#[cfg(any(test, feature = "client"))]
pub(crate) fn unknown_biomes<'a>(
    biomes: &[BiomeDef],
    trees: &'a [TreeDef],
) -> Vec<(&'a str, &'a str)> {
    let declared: BTreeSet<&str> = biomes.iter().map(|biome| biome.name.as_str()).collect();
    trees
        .iter()
        .flat_map(|tree| tree.grows.iter().map(move |growth| (tree, growth)))
        .filter(|(_, growth)| !declared.contains(growth.biome.as_str()))
        .map(|(tree, growth)| (tree.name.as_str(), growth.biome.as_str()))
        .collect()
}

/// Each biome whose climate is that of one before it, by name, with the first
/// of that climate. Both shape the height, and only the first gives its blocks
/// (ADR 0050).
// A build without the client has no log to warn in.
#[cfg(any(test, feature = "client"))]
pub(crate) fn equal_climates(biomes: &hive_worldgen::Biomes) -> Vec<(&str, &str)> {
    let climate = |biome: &hive_worldgen::Biome| (biome.temperature, biome.humidity);
    let biomes = biomes.as_slice();
    biomes
        .iter()
        .enumerate()
        .filter_map(|(index, biome)| {
            let first = biomes[..index]
                .iter()
                .find(|earlier| climate(earlier) == climate(biome))?;
            Some((biome.name.as_str(), first.name.as_str()))
        })
        .collect()
}

/// The engine's terrain of `def`, for a world whose game declared `biomes` and
/// `stages`.
///
/// # Errors
///
/// [`StreamError::UnknownBlock`] with the first block that `registry` does not
/// have, of the hills (surface, soil, rock) or of the sea (water, floor,
/// beach, whatever its share; air is in every registry),
/// [`StreamError::NoBiomes`] for a land of biomes without any, before the
/// sea's blocks are looked at, and after the land that of [`Terrain::new`].
pub(crate) fn engine_world_gen(
    registry: &BlockRegistry,
    biomes: Option<&WorldBiomes>,
    stages: Option<&WorldStages>,
    def: &WorldGenDef,
) -> Result<Terrain, StreamError> {
    let land = match def.land {
        Land::Hills(terrain) => hive_worldgen::Land::Hills(
            engine_terrain(registry, &terrain).map_err(StreamError::UnknownBlock)?,
        ),
        Land::Biomes(BiomeLayout {
            size,
            blend,
            trees,
            sea,
        }) => {
            let world = biomes.ok_or(StreamError::NoBiomes)?;
            let sea = sea
                .map(|sea| engine_sea(registry, &sea))
                .transpose()
                .map_err(StreamError::UnknownBlock)?;
            hive_worldgen::Land::Biomes {
                layout: hive_worldgen::BiomeLayout {
                    size,
                    blend,
                    trees,
                    sea,
                },
                // Cheap: the lists are shared.
                biomes: world.biomes.clone(),
                trees: world.trees.clone(),
            }
        }
        Land::Empty => hive_worldgen::Land::Empty,
    };
    let world = hive_worldgen::WorldGenDef {
        seed: def.seed,
        land,
    };
    Terrain::new(world, stages, &def.stages)
}

/// The engine's sea, or the first of its blocks that `registry` does not have.
fn engine_sea(registry: &BlockRegistry, def: &SeaDef) -> Result<hive_worldgen::Sea, BlockId> {
    // Taken apart whole, so that a new setting does not compile until it is
    // passed on.
    let SeaDef {
        level,
        share,
        size,
        coast,
        depth,
        beach_height,
        water,
        floor,
        beach,
    } = *def;
    Ok(hive_worldgen::Sea {
        level,
        share,
        size,
        coast,
        depth,
        beach_height,
        water: engine_block(registry, water)?,
        floor: engine_block(registry, floor)?,
        beach: engine_block(registry, beach)?,
    })
}

/// The engine's ray.
pub(crate) fn engine_ray(ray: &Ray) -> hive_physics::Ray {
    hive_physics::Ray {
        origin: ray.origin,
        direction: ray.direction,
        reach: ray.reach,
    }
}

/// The API's hit.
pub(crate) fn api_hit(hit: hive_physics::RayHit) -> RayHit {
    RayHit {
        block: api_pos(hit.block),
        before: hit.before.map(api_pos),
        distance: hit.distance,
    }
}

/// The engine's move of a box.
pub(crate) fn engine_box(request: &BoxMove) -> hive_physics::BoxMove {
    hive_physics::BoxMove {
        position: request.position,
        size: request.size,
        motion: request.motion,
    }
}

/// The API's result of a move.
pub(crate) fn api_moved(moved: hive_physics::Moved) -> Moved {
    Moved {
        position: moved.position,
        stopped_x: moved.stopped_x,
        stopped_y: moved.stopped_y,
        stopped_z: moved.stopped_z,
        on_ground: moved.on_ground,
        start: match moved.start {
            hive_physics::MoveStart::Free => MoveStart::Free,
            hive_physics::MoveStart::InsideBlock => MoveStart::InsideBlock,
            hive_physics::MoveStart::NotLoaded => MoveStart::NotLoaded,
            hive_physics::MoveStart::Invalid => MoveStart::Invalid,
        },
    }
}

/// The registry of the textures and blocks a game declared, not yet frozen,
/// for a world that already has those of `known` (none, as a game starts). The
/// ids it gives are those [`hive_api::Setup::with_known`] gave: the known names
/// first, in their order, then the new ones in declaration order. A known block
/// the game did not declare is solid magenta (ADR 0036); a known texture keeps
/// its name.
///
/// # Errors
///
/// What the registry refuses, which a [`hive_api::Setup`] has refused already;
/// declarations from elsewhere may still have it.
pub(crate) fn registry(
    known: &KnownNames,
    textures: &[TextureDef],
    blocks: &[BlockDef],
) -> Result<RegistryBuilder, SetupError> {
    let mut builder = RegistryBuilder::new();
    let mut ids = Vec::with_capacity(known.textures.len() + textures.len());
    for name in &known.textures {
        ids.push(builder.register_texture(name).map_err(setup_error)?);
    }
    let kept: BTreeSet<&str> = known.textures.iter().map(String::as_str).collect();
    for texture in textures {
        if !kept.contains(texture.name.as_str()) {
            ids.push(
                builder
                    .register_texture(&texture.name)
                    .map_err(setup_error)?,
            );
        }
    }
    let properties = |block: &BlockDef| {
        let textures = match block.textures {
            None => None,
            Some(faces) => Some(
                engine_textures(&ids, faces)
                    .ok_or_else(|| SetupError::UnknownTexture(block.name.clone()))?,
            ),
        };
        Ok::<_, SetupError>(BlockProperties {
            color: [block.color.r, block.color.g, block.color.b],
            opaque: block.opaque,
            textures,
        })
    };
    // By name, since there can be 65 535 of each.
    let declared: BTreeMap<&str, &BlockDef> = blocks
        .iter()
        .map(|block| (block.name.as_str(), block))
        .collect();
    let mut kept = BTreeSet::new();
    for name in &known.blocks {
        let properties = match declared.get(name.as_str()) {
            Some(block) => properties(block)?,
            None => MISSING,
        };
        builder.register(name, properties).map_err(setup_error)?;
        kept.insert(name.as_str());
    }
    for block in blocks {
        if !kept.contains(block.name.as_str()) {
            builder
                .register(&block.name, properties(block)?)
                .map_err(setup_error)?;
        }
    }
    Ok(builder)
}

/// A block the game does not declare: solid magenta, without textures (ADR
/// 0030, 0036).
const MISSING: BlockProperties = BlockProperties {
    color: [1.0, 0.0, 1.0],
    opaque: true,
    textures: None,
};

/// The engine's textures of the faces, from the ids its registry gave, or
/// `None` if a face names one past them.
fn engine_textures(
    ids: &[hive_world::TextureId],
    faces: BlockTextures,
) -> Option<hive_world::BlockTextures> {
    let get = |id: hive_api::TextureId| ids.get(id.index()).copied();
    Some(hive_world::BlockTextures {
        pos_x: get(faces.pos_x)?,
        neg_x: get(faces.neg_x)?,
        pos_y: get(faces.pos_y)?,
        neg_y: get(faces.neg_y)?,
        pos_z: get(faces.pos_z)?,
        neg_z: get(faces.neg_z)?,
    })
}

/// Declares in `builder`, after the game's blocks and in the order given, a
/// block for each name of `saved` that the game did not declare, so that a save
/// that holds it keeps it (ADR 0030): solid magenta, without textures. The ids
/// of the game's blocks do not change. `saved` must hold block names only, as
/// [`Save::block_names`](hive_persistence::Save::block_names) does.
///
/// # Errors
///
/// [`SaveError::TooManyBlocks`] if they do not all fit.
pub(crate) fn add_saved_blocks<'a>(
    builder: &mut RegistryBuilder,
    saved: impl IntoIterator<Item = &'a str>,
) -> Result<(), SaveError> {
    for name in saved {
        // Every registry has it, and its namespace would be refused.
        if name == "hive:air" {
            continue;
        }
        match builder.register(name, MISSING) {
            Ok(_) | Err(RegistryError::DuplicateName(_)) => {}
            // A save's names are well formed, and there are no textures, so
            // this is `TooManyBlocks`.
            Err(_) => return Err(SaveError::TooManyBlocks),
        }
    }
    Ok(())
}

/// The registry's refusal of a block or a texture, as a game sees it.
fn setup_error(error: RegistryError) -> SetupError {
    match error {
        RegistryError::InvalidName(name) => SetupError::InvalidName(name),
        RegistryError::ReservedNamespace(name) => SetupError::ReservedNamespace(name),
        // A repeated name of any kind is one error to a game.
        RegistryError::DuplicateName(name) | RegistryError::DuplicateTexture(name) => {
            SetupError::DuplicateName(name)
        }
        RegistryError::TooManyBlocks => SetupError::TooManyBlocks,
        RegistryError::UnknownTexture(name) => SetupError::UnknownTexture(name),
        RegistryError::TooManyTextures => SetupError::TooManyTextures,
    }
}

#[cfg(test)]
mod tests {
    use hive_api::{Color, Setup, TickRate};

    use super::*;

    #[test]
    fn positions_and_their_splits_agree_at_the_ends_of_i64() {
        let ends = [i64::MIN, i64::MIN + 31, -33, -1, 0, i64::MAX - 31, i64::MAX];
        for first in 0..ends.len() {
            // Three different values, so that swapped axes would show, and
            // each value on each axis in turn.
            let at = [0, 1, 2].map(|axis| ends[(first + axis) % ends.len()]);
            let pos = WorldPos::new(at[0], at[1], at[2]);
            let engine = engine_pos(pos);
            assert_eq!([engine.x, engine.y, engine.z], at);
            assert_eq!(api_pos(engine), pos);
            // The API's own split into chunk and local is the engine's.
            let (chunk, local) = (pos.chunk(), pos.local());
            let (their_chunk, their_local) = (engine.chunk(), engine.local());
            assert_eq!(
                [chunk.x(), chunk.y(), chunk.z()],
                [their_chunk.x(), their_chunk.y(), their_chunk.z()],
                "{at:?}"
            );
            assert_eq!(
                [local.x(), local.y(), local.z()],
                [their_local.x(), their_local.y(), their_local.z()],
                "{at:?}"
            );
        }
        assert_eq!(ChunkPos::MIN, hive_world::ChunkPos::MIN);
        assert_eq!(ChunkPos::MAX, hive_world::ChunkPos::MAX);
    }

    #[test]
    fn an_id_a_game_made_up_becomes_no_engine_id() {
        let registry = registry(&KnownNames::default(), &[], &[BlockDef::new("game:stone")])
            .unwrap()
            .build();
        for known in [0, 1] {
            let id = engine_block(&registry, BlockId::new(known)).unwrap();
            assert_eq!(api_block(id), BlockId::new(known));
        }
        for made_up in [2, u16::MAX] {
            let id = BlockId::new(made_up);
            assert_eq!(engine_block(&registry, id), Err(id));
        }
    }

    #[test]
    fn the_registry_keeps_what_was_declared_under_the_ids_setup_gave() {
        let mut setup = Setup::new(TickRate::DEFAULT);
        let [a, b] = ["game:a", "game:b"].map(|name| {
            setup
                .texture(&TextureDef {
                    name: name.to_owned(),
                    png: Vec::new(),
                    path: None,
                })
                .unwrap()
        });
        let mut red = BlockDef::new("game:red");
        red.color = Color {
            r: 1.0,
            g: 0.0,
            b: 0.0,
        };
        red.opaque = false;
        red.textures = Some(BlockTextures::column(a, b, a));
        let red_id = setup.block(&red).unwrap();
        let white_id = setup.block(&BlockDef::new("game:white")).unwrap();

        let declared = setup.into_declarations();
        let registry = registry(&KnownNames::default(), &declared.textures, &declared.blocks)
            .unwrap()
            .build();
        assert_eq!(registry.len(), 3);
        assert_eq!(registry.texture_count(), 2);
        let id = engine_block(&registry, white_id).unwrap();
        assert_eq!(registry.id("game:white"), Some(id));
        let kept = registry
            .properties(engine_block(&registry, red_id).unwrap())
            .unwrap();
        assert_eq!(
            kept.color.map(f32::to_bits),
            [1.0_f32, 0.0, 0.0].map(f32::to_bits)
        );
        assert!(!kept.opaque);
        let faces = kept.textures.unwrap().by_face();
        assert_eq!(faces.map(hive_world::TextureId::index), [1, 1, 0, 0, 1, 1]);
    }

    /// The API's `Setup` checks what the registry checks, by rules of its own.
    #[test]
    fn setup_and_the_registry_agree_on_names_and_limits() {
        // 128 bytes is the longest name; 129 is one too many.
        let longest = format!("a:{}", "b".repeat(126));
        let too_long = format!("a:{}", "b".repeat(127));
        for name in [
            "a:b", "g_1:j_2", "", "a", ":b", "a:", "A:b", "a:b:c", "a b:c", "a:é", &longest,
            &too_long,
        ] {
            let accepted = Setup::new(TickRate::DEFAULT)
                .block(&BlockDef::new(name))
                .is_ok();
            assert_eq!(accepted, hive_world::is_valid_name(name), "{name:?}");
        }
        assert!(hive_world::is_valid_name(&longest));
        assert!(!hive_world::is_valid_name(&too_long));

        let texture = |i: usize| TextureDef {
            name: format!("t:t{i}"),
            png: Vec::new(),
            path: None,
        };
        let mut setup = Setup::new(TickRate::DEFAULT);
        for i in 0..hive_world::MAX_TEXTURES {
            setup.texture(&texture(i)).unwrap();
        }
        assert_eq!(
            setup.texture(&texture(hive_world::MAX_TEXTURES)),
            Err(SetupError::TooManyTextures)
        );
        let declared = setup.into_declarations();
        assert!(registry(&KnownNames::default(), &declared.textures, &[]).is_ok());
    }

    #[test]
    fn declarations_no_setup_checked_are_refused_by_the_registry() {
        let mut block = BlockDef::new("game:stone");
        block.textures = Some(BlockTextures::all(hive_api::TextureId::new(0)));
        assert_eq!(
            registry(&KnownNames::default(), &[], &[block]).map(drop),
            Err(SetupError::UnknownTexture("game:stone".to_owned()))
        );
        let twice = [BlockDef::new("game:a"), BlockDef::new("game:a")];
        assert_eq!(
            registry(&KnownNames::default(), &[], &twice).map(drop),
            Err(SetupError::DuplicateName("game:a".to_owned()))
        );
    }

    #[test]
    fn known_names_keep_their_ids_and_the_dropped_block_turns_magenta() {
        let known = KnownNames {
            blocks: ["game:a", "game:b"].map(String::from).to_vec(),
            textures: ["game:x", "game:y"].map(String::from).to_vec(),
        };
        let mut setup = Setup::with_known(TickRate::DEFAULT, &known);
        // `game:x` and `game:a` are gone, `game:z` and `game:c` are new.
        let [z, y] = ["game:z", "game:y"].map(|name| {
            setup
                .texture(&TextureDef {
                    name: name.to_owned(),
                    png: Vec::new(),
                    path: None,
                })
                .unwrap()
        });
        let mut c = BlockDef::new("game:c");
        c.textures = Some(BlockTextures::column(z, y, z));
        let c_id = setup.block(&c).unwrap();
        let b_id = setup.block(&BlockDef::new("game:b")).unwrap();

        let declared = setup.into_declarations();
        let built = registry(&known, &declared.textures, &declared.blocks)
            .unwrap()
            .build();
        assert_eq!(built.len(), 4);
        for (name, id) in [("game:b", b_id), ("game:c", c_id)] {
            assert_eq!(built.id(name).map(api_block), Some(id), "{name}");
        }
        assert_eq!(built.texture_count(), 3, "`game:x` keeps its layer");
        let gone = built.properties(built.id("game:a").unwrap()).unwrap();
        assert_eq!(*gone, MISSING);
        let faces = built
            .properties(built.id("game:c").unwrap())
            .unwrap()
            .textures
            .unwrap();
        assert_eq!(
            faces.by_face().map(hive_world::TextureId::index),
            [1, 1, 2, 2, 1, 1]
        );
    }

    #[test]
    fn saved_blocks_the_game_lacks_come_after_its_own_and_must_fit() {
        let mut builder =
            registry(&KnownNames::default(), &[], &[BlockDef::new("game:stone")]).unwrap();
        add_saved_blocks(&mut builder, ["game:glass", "hive:air", "game:stone"]).unwrap();
        let built = builder.build();
        let stone = built.id("game:stone").unwrap();
        let glass = built.id("game:glass").unwrap();
        assert_eq!((stone.index(), glass.index(), built.len()), (1, 2, 3));
        let kept = built.properties(glass).unwrap();
        assert_eq!(
            kept.color.map(f32::to_bits),
            [1.0_f32, 0.0, 1.0].map(f32::to_bits)
        );
        assert!(kept.opaque && kept.textures.is_none());

        let mut full = RegistryBuilder::new();
        let properties = *built.properties(stone).unwrap();
        for i in 0..65_535 {
            full.register(&format!("t:b{i}"), properties).unwrap();
        }
        assert_eq!(
            add_saved_blocks(&mut full, ["game:glass"]),
            Err(SaveError::TooManyBlocks)
        );
    }

    /// A biome all of air, of the climate and color given.
    fn biome(name: &str, temperature: f32, red: f32) -> BiomeDef {
        BiomeDef {
            name: name.to_owned(),
            color: Color {
                r: red,
                g: 0.0,
                b: 0.0,
            },
            climate: hive_api::Climate {
                temperature,
                humidity: 0.5,
            },
            land: TerrainDef {
                base_height: 1.0,
                amplitude: 2.0,
                wavelength: 64.0,
                octaves: 3,
                roughness: 0.5,
                soil_depth: 2,
                surface: BlockId::AIR,
                soil: BlockId::AIR,
                rock: BlockId::AIR,
            },
            high: Some(HighGround {
                from: 9.0,
                surface: BlockId::AIR,
                soil: BlockId::AIR,
            }),
        }
    }

    #[test]
    fn the_biomes_and_their_colors_are_in_the_order_of_their_names() {
        let registry = RegistryBuilder::new().build();
        assert!(engine_biomes(&registry, &[], &[]).is_none());
        let declared = [biome("t:c", 0.1, 3.0), biome("t:a", 0.2, 1.0)];
        let world = engine_biomes(&registry, &declared, &[]).expect("two");
        let biomes = world.biomes.as_slice();
        assert_eq!(biomes[0].name, "t:a");
        assert_eq!(biomes[0].temperature.to_bits(), 0.2_f32.to_bits());
        assert_eq!(biomes[0].land.octaves, 3);
        assert_eq!(
            biomes[1].high.expect("high").from.to_bits(),
            9.0_f32.to_bits()
        );
        let reds: Vec<f32> = world.colors.iter().map(|color| color.r).collect();
        assert_eq!(reds, [1.0, 3.0]);
    }

    #[test]
    fn trees_are_the_engines_with_their_biomes_and_blocks() {
        let registry = registry(&KnownNames::default(), &[], &[BlockDef::new("t:wood")])
            .unwrap()
            .build();
        let wood = BlockId::new(1);
        let grows = |biome: &str| hive_api::Growth {
            biome: biome.to_owned(),
            density: 2.0,
        };
        let cone = Crown {
            leaves: wood,
            shape: CrownShape::Cone {
                radius: 3,
                height: 8,
            },
        };
        let tree = |name: &str, grows| TreeDef {
            name: name.to_owned(),
            trunk: wood,
            height: [2, 4],
            crown: Some(cone),
            spacing: 6,
            on: vec![wood],
            grows,
        };
        let biomes = [biome("t:a", 0.5, 0.0)];
        let trees = [
            tree("t:pine", vec![grows("t:gone"), grows("t:a")]),
            tree("t:oak", vec![grows("t:other")]),
        ];
        assert_eq!(
            unknown_biomes(&biomes, &trees),
            [("t:pine", "t:gone"), ("t:oak", "t:other")]
        );
        let world = engine_biomes(&registry, &biomes, &trees).expect("one");
        let id = registry.id("t:wood").unwrap();
        assert_eq!(
            world.trees.as_slice(),
            [hive_worldgen::Tree {
                name: "t:pine".to_owned(),
                trunk: id,
                height: [2, 4],
                crown: Some(hive_worldgen::Crown {
                    leaves: id,
                    shape: hive_worldgen::CrownShape::Cone {
                        radius: 3,
                        height: 8,
                    },
                }),
                spacing: 6,
                on: vec![id],
                grows: vec![("t:a".to_owned(), 2.0)],
            }]
        );
        let def = WorldGenDef {
            seed: 1,
            land: Land::Biomes(BiomeLayout {
                size: 512.0,
                blend: 0.1,
                trees: 2.0,
                sea: None,
            }),
            stages: Vec::new(),
        };
        let terrain = engine_world_gen(&registry, Some(&world), None, &def).unwrap();
        let hive_worldgen::Land::Biomes { layout, trees, .. } = terrain.world.land else {
            panic!("the biomes");
        };
        assert_eq!(layout.trees.to_bits(), 2.0_f32.to_bits());
        assert_eq!(trees, world.trees);
    }

    #[test]
    fn a_climate_that_two_biomes_have_is_found_after_clamping() {
        let registry = RegistryBuilder::new().build();
        let declared = [
            biome("t:a", 1.0, 0.0),
            biome("t:b", 0.5, 0.0),
            biome("t:c", 7.0, 0.0),
            biome("t:d", 2.0, 0.0),
        ];
        let world = engine_biomes(&registry, &declared, &[]).expect("four");
        assert_eq!(
            equal_climates(&world.biomes),
            [("t:c", "t:a"), ("t:d", "t:a")]
        );
    }
}
