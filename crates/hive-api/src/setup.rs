//! What a game declares before its first tick: its actions, parameters,
//! textures, blocks, sounds, biomes, trees and stages of generation.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::ops::RangeInclusive;

use crate::{
    ActionId, BiomeDef, BlockId, BlockTextures, Button, Color, MAX_ACTIONS, MAX_PARAMS, MAX_SOUNDS,
    ParamDef, ParamId, SoundDef, SoundId, StageDef, StageId, TextureId, TickRate, TreeDef,
};

/// The most textures a game declares: the layers of one texture array (ADR
/// 0016).
const MAX_TEXTURES: usize = 256;

/// The most biomes a game declares: the engine keeps the biome of a column in
/// a byte (ADR 0049).
const MAX_BIOMES: usize = 256;

/// The most trees a game declares, and the most surfaces and biomes one names:
/// what keeps a save able to record them all (ADR 0052). `hive-worldgen` has
/// the same limits.
const MAX_TREES: usize = 256;
const MAX_TREE_SURFACES: usize = 16;
const MAX_TREE_BIOMES: usize = 64;

/// The most stages of generation a game declares, the most values one has and
/// the longest the name of a value may be, in bytes: what keeps a save able to
/// record them all (ADR 0057).
const MAX_STAGES: usize = 32;
const MAX_STAGE_VALUES: usize = 16;
const MAX_VALUE_NAME_LEN: usize = 64;

/// The longest side of a region of a stage's map, in chunks (ADR 0059), and the
/// most blocks a stage may move the ground by (ADR 0060). `hive-worldgen` has
/// the same limits.
const MAX_MAP_SIDE: u16 = 256;
const MAX_GROUND_LIMIT: u16 = 256;

/// The longest the name of anything a game declares may be, in bytes. The same
/// limit as `hive-world`'s: a save writes a name beside a few words of its own,
/// in a string of at most 65 535 bytes, and 128 is far above what any real name
/// needs.
const MAX_NAME_LEN: usize = 128;

/// An action as declared: its name and the button it is bound to by default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionDef {
    /// The name, `namespace:name`.
    pub name: String,
    /// The button bound to the action until a player rebinds it.
    pub default: Button,
}

/// A texture as declared: its name and the bytes of its picture (ADR 0016).
///
/// [`texture!`](crate::texture!) builds one from a file of the game's crate.
///
/// [`Setup::texture`] checks the name and the number of textures, not the
/// picture: the client decodes it when it starts, and a headless build never
/// looks at it. A texture that can be drawn is a PNG that is square, opaque,
/// of a power-of-two side up to 256, the same side for all of a game's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextureDef {
    /// The name, `namespace:name`; the `hive` namespace is the engine's.
    pub name: String,
    /// The bytes of a PNG file.
    pub png: Vec<u8>,
    /// The file the bytes came from, if the game wants it known: what hot
    /// reload watches on desktop (`Config::hot_reload`). A file that does not
    /// exist is not an error: it is logged and not watched.
    pub path: Option<String>,
}

/// A block as declared: its name and what the engine draws it with.
///
/// It holds only engine properties (ADR 0012); the game keeps its own rules
/// for a block (hardness, drops) indexed by the [`BlockId`] that
/// [`Setup::block`] returns.
#[derive(Clone, Debug, PartialEq)]
pub struct BlockDef {
    /// The name, `namespace:name`; the `hive` namespace is the engine's.
    pub name: String,
    /// The block's debug color, linear RGB: what a block without textures is
    /// drawn with, and every block while textures are off. When drawn, a
    /// channel outside `0.0..=1.0` is clamped to it (NaN is 0), and the color
    /// is rounded to 256 steps a channel of its sRGB encoding (ADR 0042).
    pub color: Color,
    /// Whether the block hides the faces of its neighbours that touch it. Set
    /// it to `false` for a block you can see through; the block's own faces
    /// are drawn either way.
    pub opaque: bool,
    /// The textures of the block's faces, from [`Setup::texture`], or `None`
    /// for a block drawn with its [`color`](Self::color). A textured block is
    /// shown as its pictures are: the color does not tint them.
    pub textures: Option<BlockTextures>,
}

impl BlockDef {
    /// An opaque block named `name`, white and without textures until its
    /// fields are set.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            color: Color {
                r: 1.0,
                g: 1.0,
                b: 1.0,
            },
            opaque: true,
            textures: None,
        }
    }
}

/// A mistake in what a game declared in [`Game::init`](crate::Game::init).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SetupError {
    /// The name is not `namespace:name` with both parts non-empty and made of
    /// `[a-z0-9_]`, or is longer than 128 bytes.
    InvalidName(String),
    /// A declaration of this kind has the name already: actions and parameters
    /// share one namespace; blocks, textures, sounds, biomes, trees and stages
    /// each have their own (ADR 0012, 0027, 0049, 0052, 0057).
    DuplicateName(String),
    /// The name of a block, a texture, a sound, a biome, a tree or a stage is in
    /// the `hive` namespace, which is the engine's.
    ReservedNamespace(String),
    /// The default button is already the default of another action.
    DuplicateButton(Button),
    /// More than 256 actions.
    TooManyActions,
    /// The parameter with this name has a bound that is not finite, a `min`
    /// above its `max`, or a default outside `min..=max`.
    InvalidRange(String),
    /// More than 32 parameters.
    TooManyParams,
    /// More than 65 535 blocks besides `hive:air`.
    TooManyBlocks,
    /// More than 256 textures.
    TooManyTextures,
    /// More than 1024 sounds.
    TooManySounds,
    /// The block with this name has a face with a texture that was not
    /// declared.
    UnknownTexture(String),
    /// More than 256 biomes.
    TooManyBiomes,
    /// The biome with this name names a block that is neither `hive:air` nor
    /// one declared before it, or the tree with this name one that is not
    /// declared before it (air included).
    UnknownBlock(String),
    /// More than 256 trees.
    TooManyTrees,
    /// The tree with this name names more than 16 surfaces or 64 biomes.
    TreeTooLarge(String),
    /// More than 32 stages.
    TooManyStages,
    /// The stage with this name has more than 16 values.
    TooManyValues(String),
    /// The stage with this name has a value whose name is not 1 to 64 of
    /// `[a-z0-9_]`, or two of one name.
    InvalidValue(String),
    /// The stage with this name has a map whose regions are not of a power of
    /// two of chunks a side, from 1 to 256.
    InvalidMap(String),
    /// The stage with this name moves the ground by more than 256 blocks.
    InvalidGround(String),
    /// Stages are declared and [`Game::stages`](crate::Game::stages) gives
    /// none.
    NoStages,
}

impl fmt::Display for SetupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidName(name) => write!(
                f,
                "invalid name {}: expected `namespace:name`, \
                 both parts non-empty and made of a-z, 0-9 and _, \
                 at most {MAX_NAME_LEN} bytes in all",
                Shown(name)
            ),
            Self::DuplicateName(name) => {
                write!(
                    f,
                    "{name:?} is declared twice (actions and parameters share names, \
                     blocks, textures, sounds, biomes, trees and stages each have their own)"
                )
            }
            Self::ReservedNamespace(name) => {
                write!(
                    f,
                    "{name:?} is in the `hive` namespace, which is the engine's"
                )
            }
            Self::DuplicateButton(button) => {
                write!(f, "{button:?} is the default button of two actions")
            }
            Self::TooManyActions => {
                write!(f, "more than {MAX_ACTIONS} actions declared")
            }
            Self::InvalidRange(name) => write!(
                f,
                "parameter {name:?}: the range must be finite with min <= max, \
                 and the default inside it"
            ),
            Self::TooManyParams => {
                write!(f, "more than {MAX_PARAMS} parameters declared")
            }
            Self::TooManyBlocks => {
                write!(f, "more than 65535 blocks declared besides hive:air")
            }
            Self::TooManyTextures => {
                write!(f, "more than {MAX_TEXTURES} textures declared")
            }
            Self::TooManySounds => {
                write!(f, "more than {MAX_SOUNDS} sounds declared")
            }
            Self::UnknownTexture(name) => {
                write!(f, "block {name:?} names a texture that was not declared")
            }
            Self::TooManyBiomes => {
                write!(f, "more than {MAX_BIOMES} biomes declared")
            }
            Self::UnknownBlock(name) => {
                write!(
                    f,
                    "the biome or tree {name:?} names a block that was not declared"
                )
            }
            Self::TooManyTrees => {
                write!(f, "more than {MAX_TREES} trees declared")
            }
            Self::TreeTooLarge(name) => write!(
                f,
                "the tree {name:?} names more than {MAX_TREE_SURFACES} surfaces \
                 or {MAX_TREE_BIOMES} biomes"
            ),
            Self::TooManyStages => {
                write!(f, "more than {MAX_STAGES} stages declared")
            }
            Self::TooManyValues(name) => write!(
                f,
                "the stage {name:?} has more than {MAX_STAGE_VALUES} values"
            ),
            Self::InvalidValue(name) => write!(
                f,
                "the stage {name:?} has a value whose name is not 1 to \
                 {MAX_VALUE_NAME_LEN} of a-z, 0-9 and _, or two of one name"
            ),
            Self::InvalidMap(name) => write!(
                f,
                "the map of the stage {name:?} has regions whose side is not a \
                 power of two of chunks up to {MAX_MAP_SIDE}"
            ),
            Self::InvalidGround(name) => write!(
                f,
                "the stage {name:?} moves the ground by more than \
                 {MAX_GROUND_LIMIT} blocks"
            ),
            Self::NoStages => {
                write!(f, "stages are declared, but `Game::stages` gives none")
            }
        }
    }
}

impl std::error::Error for SetupError {}

/// How many characters of a name too long to be one an error shows: enough to
/// find it in the game's code.
const SHOWN_CHARS: usize = 32;

/// A refused name as an error shows it: quoted and whole, or, past
/// [`MAX_NAME_LEN`], its start and its length, so that the message stays
/// readable.
struct Shown<'a>(&'a str);

impl fmt::Display for Shown<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = self.0;
        if name.len() <= MAX_NAME_LEN {
            return write!(f, "{name:?}");
        }
        // By characters: a refused name may hold any text.
        let start: String = name.chars().take(SHOWN_CHARS).collect();
        write!(f, "{start:?}... ({} bytes)", name.len())
    }
}

/// The names of the blocks and textures a world already has, each in the order
/// of its ids: what `init` is started with on a reload, so that a name keeps its
/// id (ADR 0036). Empty as a game starts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KnownNames {
    /// The blocks, by [`BlockId`] from 1: `hive:air`, id 0, is not listed.
    pub blocks: Vec<String>,
    /// The textures, by [`TextureId`].
    pub textures: Vec<String>,
}

/// What [`Game::init`](crate::Game::init) declared, as plain data: each list
/// is in declaration order. That is the order of its ids, except for blocks and
/// textures declared with [`KnownNames`], whose ids [`Setup`] documents.
///
/// [`Setup`] checks every declaration, so what it gives is consistent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Declarations {
    /// The actions, by [`ActionId`].
    pub actions: Vec<ActionDef>,
    /// The parameters, by [`ParamId`].
    pub params: Vec<ParamDef>,
    /// The textures, in declaration order.
    pub textures: Vec<TextureDef>,
    /// The blocks, in declaration order: `hive:air` is not declared.
    pub blocks: Vec<BlockDef>,
    /// The sounds, by [`SoundId`].
    pub sounds: Vec<SoundDef>,
    /// The biomes, in declaration order; the engine orders them by name.
    pub biomes: Vec<BiomeDef>,
    /// The trees, in declaration order; the engine orders them by name.
    pub trees: Vec<TreeDef>,
    /// The stages, by [`StageId`].
    pub stages: Vec<StageDef>,
}

/// The engine's side of [`Game::init`](crate::Game::init): where a game
/// declares its actions, parameters, textures, blocks, sounds, biomes, trees
/// and stages and learns the tick rate.
///
/// A block or a texture with one of the [`KnownNames`] it was made with gets the
/// id of that name; each other takes the next id after all of them, in
/// declaration order (ADR 0036). Without known names, ids are the declaration
/// order.
#[derive(Debug)]
pub struct Setup {
    tick_rate: TickRate,
    declared: Declarations,
    /// The names of `declared.textures`, to find a repeated one.
    texture_names: BTreeSet<String>,
    /// The names of `declared.blocks`, to find a repeated one without
    /// comparing each of 65 535 with all before it.
    block_names: BTreeSet<String>,
    /// The id of each name the world already has.
    known_blocks: BTreeMap<String, u16>,
    known_textures: BTreeMap<String, u16>,
    /// The id the next block of an unknown name takes, and the same for a
    /// texture; wider than an id, to say that none is left.
    next_block: usize,
    next_texture: usize,
    /// The texture ids given in this setup, which alone a block may name.
    texture_ids: BTreeSet<usize>,
    /// The block ids given in this setup, which alone a biome or a tree may
    /// name, a biome also `hive:air`.
    block_ids: BTreeSet<usize>,
}

impl Setup {
    /// A setup with nothing declared, for a simulation at `tick_rate`.
    pub fn new(tick_rate: TickRate) -> Self {
        Self::with_known(tick_rate, &KnownNames::default())
    }

    /// [`new`](Self::new) for a world that already has the blocks and textures
    /// of `known`, which keep their ids if declared again (ADR 0036). The names
    /// are trusted: the engine gives them.
    pub fn with_known(tick_rate: TickRate, known: &KnownNames) -> Self {
        // The engine has at most 65 535 blocks and 256 textures, so the ids
        // fit; a name past them would be none of its, and is left out.
        let ids = |names: &[String], first: usize| {
            names
                .iter()
                .zip(first..)
                .filter_map(|(name, id)| Some((name.clone(), u16::try_from(id).ok()?)))
                .collect()
        };
        Self {
            tick_rate,
            declared: Declarations::default(),
            texture_names: BTreeSet::new(),
            block_names: BTreeSet::new(),
            known_blocks: ids(&known.blocks, 1),
            known_textures: ids(&known.textures, 0),
            // `hive:air` has id 0.
            next_block: known.blocks.len() + 1,
            next_texture: known.textures.len(),
            texture_ids: BTreeSet::new(),
            block_ids: BTreeSet::new(),
        }
    }

    /// What was declared, once `init` has returned.
    pub fn into_declarations(self) -> Declarations {
        self.declared
    }

    /// The tick rate the simulation will run at.
    pub fn tick_rate(&self) -> TickRate {
        self.tick_rate
    }

    /// Declares an action named `name` (`namespace:name`) bound to `default`.
    ///
    /// Handles come in declaration order, from 0.
    ///
    /// # Errors
    ///
    /// [`SetupError::InvalidName`] if `name` is malformed,
    /// [`SetupError::DuplicateName`] if it is declared already,
    /// [`SetupError::DuplicateButton`] if `default` is the default of another
    /// action, [`SetupError::TooManyActions`] past 256 actions.
    pub fn action(&mut self, name: &str, default: Button) -> Result<ActionId, SetupError> {
        if !is_valid_name(name) {
            return Err(SetupError::InvalidName(name.to_owned()));
        }
        if self.is_declared(name) {
            return Err(SetupError::DuplicateName(name.to_owned()));
        }
        if self.declared.actions.iter().any(|a| a.default == default) {
            return Err(SetupError::DuplicateButton(default));
        }
        let Ok(index) = u8::try_from(self.declared.actions.len()) else {
            return Err(SetupError::TooManyActions);
        };
        self.declared.actions.push(ActionDef {
            name: name.to_owned(),
            default,
        });
        Ok(ActionId::new(index))
    }

    /// Declares a parameter named `name` (`namespace:name`), an `f32` that
    /// tools can change within `range`, starting at `default` (ADR 0007).
    ///
    /// Handles come in declaration order, from 0. Parameters and actions
    /// share one namespace. The game keeps the value in its own state, set
    /// from [`TickInput::param`](crate::TickInput::param), and must start
    /// with the same `default`, since `present` may run before the first tick.
    ///
    /// # Errors
    ///
    /// [`SetupError::InvalidName`] if `name` is malformed,
    /// [`SetupError::InvalidRange`] if a bound is not finite, `min` is above
    /// `max` or `default` is outside the range,
    /// [`SetupError::DuplicateName`] if an action or parameter has the name
    /// already, [`SetupError::TooManyParams`] past 32 parameters. They are
    /// checked in that order.
    pub fn param(
        &mut self,
        name: &str,
        range: RangeInclusive<f32>,
        default: f32,
    ) -> Result<ParamId, SetupError> {
        if !is_valid_name(name) {
            return Err(SetupError::InvalidName(name.to_owned()));
        }
        let (min, max) = (*range.start(), *range.end());
        // `contains` is false for a NaN default, so only the bounds need
        // `is_finite`; it also refuses infinite ones, which cannot be dragged.
        if !(min.is_finite() && max.is_finite() && min <= max && range.contains(&default)) {
            return Err(SetupError::InvalidRange(name.to_owned()));
        }
        if self.is_declared(name) {
            return Err(SetupError::DuplicateName(name.to_owned()));
        }
        let index = u8::try_from(self.declared.params.len())
            .ok()
            .filter(|&index| usize::from(index) < MAX_PARAMS)
            .ok_or(SetupError::TooManyParams)?;
        self.declared.params.push(ParamDef {
            name: name.to_owned(),
            min,
            max,
            default,
        });
        Ok(ParamId::new(index))
    }

    /// Declares a texture (ADR 0016) and returns its handle, for the
    /// [`textures`](BlockDef::textures) of a block.
    ///
    /// Handles come in declaration order, from 0, or with [`KnownNames`] as
    /// [`Setup`] says. Textures have their own names: one may share its name
    /// with a block, an action or a parameter. The picture is not decoded here
    /// (see [`TextureDef`]).
    ///
    /// # Errors
    ///
    /// [`SetupError::InvalidName`] if the name is malformed,
    /// [`SetupError::ReservedNamespace`] if it is in the `hive` namespace,
    /// [`SetupError::DuplicateName`] if a texture has it already,
    /// [`SetupError::TooManyTextures`] past 256 textures, the known ones
    /// counted whether declared again or not. They are checked in that order.
    pub fn texture(&mut self, def: &TextureDef) -> Result<TextureId, SetupError> {
        let name = def.name.as_str();
        check_name(name)?;
        if self.texture_names.contains(name) {
            return Err(SetupError::DuplicateName(name.to_owned()));
        }
        let index = if let Some(&index) = self.known_textures.get(name) {
            index
        } else {
            let index = u16::try_from(self.next_texture)
                .ok()
                .filter(|&index| usize::from(index) < MAX_TEXTURES)
                .ok_or(SetupError::TooManyTextures)?;
            self.next_texture += 1;
            index
        };
        self.texture_names.insert(name.to_owned());
        self.texture_ids.insert(usize::from(index));
        self.declared.textures.push(def.clone());
        Ok(TextureId::new(index))
    }

    /// Declares a sound (ADR 0027) and returns its handle, for
    /// [`World::play_sound`](crate::World::play_sound).
    ///
    /// Handles come in declaration order, from 0. Sounds have their own
    /// names: one may share its name with anything of another kind. The file
    /// is not decoded here (see [`SoundDef`]).
    ///
    /// # Errors
    ///
    /// [`SetupError::InvalidName`] if the name is malformed,
    /// [`SetupError::ReservedNamespace`] if it is in the `hive` namespace,
    /// [`SetupError::DuplicateName`] if a sound has it already,
    /// [`SetupError::TooManySounds`] past 1024 sounds. They are checked in
    /// that order.
    pub fn sound(&mut self, def: &SoundDef) -> Result<SoundId, SetupError> {
        let name = def.name.as_str();
        check_name(name)?;
        if self.declared.sounds.iter().any(|sound| sound.name == name) {
            return Err(SetupError::DuplicateName(name.to_owned()));
        }
        let index = u16::try_from(self.declared.sounds.len())
            .ok()
            .filter(|&index| usize::from(index) < MAX_SOUNDS)
            .ok_or(SetupError::TooManySounds)?;
        self.declared.sounds.push(def.clone());
        Ok(SoundId::new(index))
    }

    /// Declares a block (ADR 0012) and returns its handle.
    ///
    /// Ids come in declaration order, from 1, or with [`KnownNames`] as
    /// [`Setup`] says: 0 is `hive:air`, which every game has and no game
    /// declares. Blocks have their own names: one may share its name with an
    /// action or a parameter. After `init` the blocks are frozen, once the
    /// engine has added those a save names and the game did not declare
    /// (`Runner::open`), until a reload of a hosted game runs `init` again (ADR
    /// 0036).
    ///
    /// # Errors
    ///
    /// [`SetupError::InvalidName`] if the name is malformed,
    /// [`SetupError::ReservedNamespace`] if it is in the `hive` namespace,
    /// [`SetupError::DuplicateName`] if a block has it already,
    /// [`SetupError::TooManyBlocks`] past 65 535 blocks, the known ones counted
    /// whether declared again or not,
    /// [`SetupError::UnknownTexture`] if a face has an id that no texture
    /// declared here got (an id of another `Setup` that is also one of these
    /// passes: it is only a number). They are checked in that order.
    pub fn block(&mut self, def: &BlockDef) -> Result<BlockId, SetupError> {
        let name = def.name.as_str();
        check_name(name)?;
        if self.block_names.contains(name) {
            return Err(SetupError::DuplicateName(name.to_owned()));
        }
        let known_id = self.known_blocks.get(name).copied();
        let id = match known_id {
            Some(id) => id,
            None => u16::try_from(self.next_block).map_err(|_| SetupError::TooManyBlocks)?,
        };
        let known = |id: TextureId| self.texture_ids.contains(&id.index());
        if let Some(faces) = def.textures
            && !faces.by_face().into_iter().all(known)
        {
            return Err(SetupError::UnknownTexture(name.to_owned()));
        }
        if known_id.is_none() {
            self.next_block += 1;
        }
        self.block_names.insert(name.to_owned());
        self.block_ids.insert(usize::from(id));
        self.declared.blocks.push(def.clone());
        Ok(BlockId::new(id))
    }

    /// Declares a biome (ADR 0049), which every world whose terrain asks for
    /// [`Land::Biomes`](crate::Land::Biomes) is made of.
    ///
    /// No handle comes back: a biome is named. Biomes have their own names:
    /// one may share its name with anything of another kind. The order they
    /// are declared in changes nothing.
    ///
    /// # Errors
    ///
    /// [`SetupError::InvalidName`] if the name is malformed,
    /// [`SetupError::ReservedNamespace`] if it is in the `hive` namespace,
    /// [`SetupError::DuplicateName`] if a biome has it already,
    /// [`SetupError::TooManyBiomes`] past 256 biomes,
    /// [`SetupError::UnknownBlock`] if the land or the high ground names a
    /// block that is neither `hive:air` nor one declared here already. They are
    /// checked in that order.
    pub fn biome(&mut self, def: BiomeDef) -> Result<(), SetupError> {
        let name = def.name.as_str();
        check_name(name)?;
        if self.declared.biomes.iter().any(|biome| biome.name == name) {
            return Err(SetupError::DuplicateName(name.to_owned()));
        }
        if self.declared.biomes.len() >= MAX_BIOMES {
            return Err(SetupError::TooManyBiomes);
        }
        let known = |id: BlockId| id == BlockId::AIR || self.block_ids.contains(&id.index());
        let land = [def.land.surface, def.land.soil, def.land.rock];
        let high = def.high.iter().flat_map(|high| [high.surface, high.soil]);
        if !land.into_iter().chain(high).all(known) {
            return Err(SetupError::UnknownBlock(name.to_owned()));
        }
        self.declared.biomes.push(def);
        Ok(())
    }

    /// Declares a tree (ADR 0052), which grows in the biomes it names of every
    /// world whose terrain asks for [`Land::Biomes`](crate::Land::Biomes).
    ///
    /// No handle comes back: a tree is named. Trees have their own names: one
    /// may share its name with anything of another kind. The order they are
    /// declared in changes nothing. The biomes it names need not be declared,
    /// here or at all: the engine warns of one no module declared and leaves it
    /// out.
    ///
    /// # Errors
    ///
    /// [`SetupError::InvalidName`] if the name is malformed,
    /// [`SetupError::ReservedNamespace`] if it is in the `hive` namespace,
    /// [`SetupError::DuplicateName`] if a tree has it already,
    /// [`SetupError::TooManyTrees`] past 256 trees,
    /// [`SetupError::TreeTooLarge`] if it names more than 16 surfaces or 64
    /// biomes, repeats counted,
    /// [`SetupError::UnknownBlock`] if its trunk, its leaves or a surface is
    /// not a block declared here already (`hive:air` is refused), and
    /// [`SetupError::InvalidName`] if the name of a biome is malformed. They
    /// are checked in that order.
    pub fn tree(&mut self, def: TreeDef) -> Result<(), SetupError> {
        let name = def.name.as_str();
        check_name(name)?;
        if self.declared.trees.iter().any(|tree| tree.name == name) {
            return Err(SetupError::DuplicateName(name.to_owned()));
        }
        if self.declared.trees.len() >= MAX_TREES {
            return Err(SetupError::TooManyTrees);
        }
        if def.on.len() > MAX_TREE_SURFACES || def.grows.len() > MAX_TREE_BIOMES {
            return Err(SetupError::TreeTooLarge(name.to_owned()));
        }
        // Air is in no setup's ids.
        let declared = |id: &BlockId| self.block_ids.contains(&id.index());
        let leaves = def.crown.iter().map(|crown| &crown.leaves);
        if !std::iter::once(&def.trunk)
            .chain(leaves)
            .chain(&def.on)
            .all(declared)
        {
            return Err(SetupError::UnknownBlock(name.to_owned()));
        }
        if let Some(growth) = def.grows.iter().find(|g| !is_valid_name(&g.biome)) {
            return Err(SetupError::InvalidName(growth.biome.clone()));
        }
        self.declared.trees.push(def);
        Ok(())
    }

    /// Declares a stage of generation (ADR 0057) and returns its handle, to
    /// list it in [`WorldGenDef::stages`](crate::WorldGenDef::stages): a
    /// declaration alone runs nothing. Its code is what
    /// [`Game::stages`](crate::Game::stages) gives.
    ///
    /// Handles come in declaration order, from 0. Stages have their own names:
    /// one may share its name with anything of another kind.
    ///
    /// # Errors
    ///
    /// [`SetupError::InvalidName`] if the name is malformed,
    /// [`SetupError::ReservedNamespace`] if it is in the `hive` namespace,
    /// [`SetupError::DuplicateName`] if a stage has it already,
    /// [`SetupError::TooManyStages`] past 32 stages,
    /// [`SetupError::TooManyValues`] past 16 values,
    /// [`SetupError::InvalidValue`] if the name of a value is not 1 to 64 of
    /// `[a-z0-9_]` or is that of another one of the stage,
    /// [`SetupError::InvalidMap`] if the side of its map's regions is not a power
    /// of two up to 256 and [`SetupError::InvalidGround`] if it moves the ground
    /// by more than 256 blocks. They are checked in that order.
    pub fn stage(&mut self, def: StageDef) -> Result<StageId, SetupError> {
        let name = def.name.as_str();
        check_name(name)?;
        if self.declared.stages.iter().any(|stage| stage.name == name) {
            return Err(SetupError::DuplicateName(name.to_owned()));
        }
        let index = u8::try_from(self.declared.stages.len())
            .ok()
            .filter(|&index| usize::from(index) < MAX_STAGES)
            .ok_or(SetupError::TooManyStages)?;
        if def.values.len() > MAX_STAGE_VALUES {
            return Err(SetupError::TooManyValues(name.to_owned()));
        }
        let names: BTreeSet<&str> = def.values.iter().map(String::as_str).collect();
        let well_formed = |name: &&str| is_word(name) && name.len() <= MAX_VALUE_NAME_LEN;
        if names.len() < def.values.len() || !names.iter().all(well_formed) {
            return Err(SetupError::InvalidValue(name.to_owned()));
        }
        let fits = |side: u16| side.is_power_of_two() && side <= MAX_MAP_SIDE;
        if !def.map.is_none_or(fits) {
            return Err(SetupError::InvalidMap(name.to_owned()));
        }
        if def.ground.is_some_and(|limit| limit > MAX_GROUND_LIMIT) {
            return Err(SetupError::InvalidGround(name.to_owned()));
        }
        self.declared.stages.push(def);
        Ok(StageId::new(index))
    }

    /// Whether an action or a parameter already has `name`.
    fn is_declared(&self, name: &str) -> bool {
        self.declared.actions.iter().any(|a| a.name == name)
            || self.declared.params.iter().any(|p| p.name == name)
    }
}

/// Whether `name` is `namespace:name`, both parts non-empty and made of
/// `[a-z0-9_]` (ADR 0012), at most [`MAX_NAME_LEN`] bytes in all. The
/// engine's own registry has the same rule, which a test of `hive` holds this
/// one to.
fn is_valid_name(name: &str) -> bool {
    name.len() <= MAX_NAME_LEN
        && name
            .split_once(':')
            .is_some_and(|(namespace, name)| is_word(namespace) && is_word(name))
}

/// Whether `text` is a part of a name, or the name of a value of a stage: not
/// empty and made of `[a-z0-9_]`.
fn is_word(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// The rule of the name of a block or a texture: well formed and not in the
/// engine's namespace.
fn check_name(name: &str) -> Result<(), SetupError> {
    if !is_valid_name(name) {
        return Err(SetupError::InvalidName(name.to_owned()));
    }
    // `is_valid_name` guarantees the one `:`.
    if name.starts_with("hive:") {
        return Err(SetupError::ReservedNamespace(name.to_owned()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Climate, Crown, CrownShape, Growth, HighGround, TerrainDef};

    fn setup() -> Setup {
        Setup::new(TickRate::DEFAULT)
    }

    /// A biome all of `block`.
    fn biome(name: &str, block: BlockId) -> BiomeDef {
        BiomeDef {
            name: name.to_owned(),
            color: Color::default(),
            climate: Climate {
                temperature: 0.5,
                humidity: 0.5,
            },
            land: TerrainDef {
                base_height: 1.0,
                amplitude: 0.0,
                wavelength: 64.0,
                octaves: 1,
                roughness: 0.5,
                soil_depth: 1,
                surface: block,
                soil: block,
                rock: block,
            },
            high: None,
        }
    }

    fn stage(name: &str, values: &[&str]) -> StageDef {
        StageDef {
            name: name.to_owned(),
            version: 1,
            values: values.iter().map(|&value| value.to_owned()).collect(),
            ..StageDef::default()
        }
    }

    #[test]
    fn stages_get_ids_in_declaration_order() {
        let mut s = setup();
        s.block(&BlockDef::new("game:b")).unwrap();
        // A name that is also a block's.
        assert_eq!(s.stage(stage("game:b", &[])), Ok(StageId::new(0)));
        let longest = "a".repeat(64);
        let values = ["amount", "0_a", &longest];
        assert_eq!(s.stage(stage("game:a", &values)), Ok(StageId::new(1)));
        let declared = s.into_declarations().stages;
        assert_eq!(declared, [stage("game:b", &[]), stage("game:a", &values)]);
    }

    #[test]
    fn a_stage_with_a_bad_name_or_value_is_refused() {
        let mut s = setup();
        s.stage(stage("game:a", &[])).unwrap();
        for name in ["islands", "game:", "Game:islands", "a:b:c"] {
            assert_eq!(
                s.stage(stage(name, &[])),
                Err(SetupError::InvalidName(name.to_owned()))
            );
        }
        let refused = || "game:b".to_owned();
        assert_eq!(
            s.stage(stage("hive:trees", &[])),
            Err(SetupError::ReservedNamespace("hive:trees".to_owned()))
        );
        assert_eq!(
            s.stage(stage("game:a", &[])),
            Err(SetupError::DuplicateName("game:a".to_owned()))
        );
        let too_long = "a".repeat(65);
        for bad in ["", "Amount", "a.b", "a:b", "é", &too_long] {
            assert_eq!(
                s.stage(stage("game:b", &["good", bad])),
                Err(SetupError::InvalidValue(refused())),
                "{bad:?}"
            );
        }
        assert_eq!(
            s.stage(stage("game:b", &["x", "y", "x"])),
            Err(SetupError::InvalidValue(refused()))
        );
        let names: Vec<String> = (0..17).map(|n| format!("v{n}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        assert_eq!(
            s.stage(stage("game:b", &names)),
            Err(SetupError::TooManyValues(refused()))
        );
        // Nothing refused was declared.
        assert_eq!(s.stage(stage("game:b", &names[..16])), Ok(StageId::new(1)));
    }

    #[test]
    fn a_stage_with_a_bad_map_or_limit_of_the_ground_is_refused() {
        let mut s = setup();
        let with = |map, ground| StageDef {
            map,
            ground,
            ..stage("game:a", &[])
        };
        let refused = || "game:a".to_owned();
        for side in [0, 3, 24, 255, 257, 512, u16::MAX] {
            assert_eq!(
                // The map is looked at first.
                s.stage(with(Some(side), Some(u16::MAX))),
                Err(SetupError::InvalidMap(refused())),
                "{side}"
            );
        }
        for limit in [257, u16::MAX] {
            assert_eq!(
                s.stage(with(Some(16), Some(limit))),
                Err(SetupError::InvalidGround(refused())),
                "{limit}"
            );
        }
        // Nothing refused was declared, and what is taken is kept as it is.
        let taken = [
            (Some(1), Some(0)),
            (Some(2), None),
            (None, Some(1)),
            (Some(256), Some(256)),
        ];
        for (index, (map, ground)) in (0..).zip(taken) {
            let def = StageDef {
                name: format!("game:{index}"),
                ..with(map, ground)
            };
            assert_eq!(s.stage(def), Ok(StageId::new(index)));
        }
        let declared = s.into_declarations().stages;
        let declared: Vec<_> = declared.iter().map(|def| (def.map, def.ground)).collect();
        assert_eq!(declared, taken);
    }

    #[test]
    fn at_most_32_stages_are_declared() {
        let mut s = setup();
        for n in 0..32 {
            s.stage(stage(&format!("game:s{n}"), &[])).unwrap();
        }
        assert_eq!(
            s.stage(stage("game:more", &[])),
            Err(SetupError::TooManyStages)
        );
    }

    #[test]
    fn biomes_are_declared_in_any_order_with_air_or_declared_blocks() {
        let mut s = setup();
        let stone = s.block(&BlockDef::new("game:stone")).unwrap();
        s.block(&BlockDef::new("game:air")).unwrap();
        s.biome(biome("game:b", stone)).unwrap();
        // Air, and a name that is also a block's.
        s.biome(biome("game:stone", BlockId::AIR)).unwrap();
        let names: Vec<_> = s
            .into_declarations()
            .biomes
            .into_iter()
            .map(|biome| biome.name)
            .collect();
        assert_eq!(names, ["game:b", "game:stone"]);
    }

    #[test]
    fn a_name_of_every_kind_is_at_most_128_bytes() {
        let name = |len: usize| format!("g:{}", "a".repeat(len - 2));
        // Each kind has its own names, but an action and a parameter share
        // one, so the parameter's differs in its last byte.
        let other = |len: usize| format!("g:{}b", "a".repeat(len - 3));
        let declare = |len: usize| {
            let mut s = setup();
            let texture = TextureDef {
                name: name(len),
                png: Vec::new(),
                path: None,
            };
            let sound = SoundDef {
                name: name(len),
                wav: Vec::new(),
            };
            [
                s.action(&name(len), Button::Space).map(drop),
                s.param(&other(len), 0.0..=1.0, 0.0).map(drop),
                s.texture(&texture).map(drop),
                s.sound(&sound).map(drop),
                s.block(&BlockDef::new(name(len))).map(drop),
                s.biome(biome(&name(len), BlockId::AIR)),
                s.tree(tree(&name(len), BlockId::new(1))),
                s.stage(stage(&name(len), &[])).map(drop),
            ]
        };
        assert_eq!(declare(128), [const { Ok(()) }; 8]);
        let refused = |name: String| Err(SetupError::InvalidName(name));
        assert_eq!(
            declare(129),
            [
                refused(name(129)),
                refused(other(129)),
                refused(name(129)),
                refused(name(129)),
                refused(name(129)),
                refused(name(129)),
                refused(name(129)),
                refused(name(129)),
            ]
        );
    }

    #[test]
    fn an_error_shows_a_name_whole_up_to_128_bytes_and_its_start_past_them() {
        let text = |name: &str| SetupError::InvalidName(name.to_owned()).to_string();
        let longest = "a".repeat(128);
        assert!(text(&longest).contains(&format!("{longest:?}:")));
        assert!(text(&longest).contains("at most 128 bytes"));
        let huge = text(&"a".repeat(65_520));
        assert!(huge.contains(&format!("{:?}... (65520 bytes)", "a".repeat(32))));
        assert!(huge.len() < 250, "{huge}");
        // Cut between characters, not bytes.
        let accents = text(&"é".repeat(100));
        assert!(accents.contains(&format!("{:?}... (200 bytes)", "é".repeat(32))));
    }

    #[test]
    fn a_biome_with_a_bad_name_is_refused() {
        let mut s = setup();
        for name in ["plains", "game:", "Game:plains", "a:b:c"] {
            assert_eq!(
                s.biome(biome(name, BlockId::AIR)),
                Err(SetupError::InvalidName(name.to_owned())),
                "{name:?}"
            );
        }
        assert_eq!(
            s.biome(biome("hive:plains", BlockId::AIR)),
            Err(SetupError::ReservedNamespace("hive:plains".to_owned()))
        );
        s.biome(biome("game:plains", BlockId::AIR)).unwrap();
        assert_eq!(
            s.biome(biome("game:plains", BlockId::AIR)),
            Err(SetupError::DuplicateName("game:plains".to_owned()))
        );
        assert_eq!(s.into_declarations().biomes.len(), 1);
    }

    #[test]
    fn a_biome_naming_a_block_not_declared_is_refused() {
        let mut s = setup();
        let stone = s.block(&BlockDef::new("game:stone")).unwrap();
        let other = BlockId::new(7);
        let unknown = Err(SetupError::UnknownBlock("game:a".to_owned()));
        for field in 0..5 {
            let mut def = biome("game:a", stone);
            let mut high = HighGround {
                from: 9.0,
                surface: stone,
                soil: stone,
            };
            let land = &mut def.land;
            *[
                &mut land.surface,
                &mut land.soil,
                &mut land.rock,
                &mut high.surface,
                &mut high.soil,
            ][field] = other;
            def.high = Some(high);
            assert_eq!(s.biome(def), unknown, "{field}");
        }
        assert!(s.into_declarations().biomes.is_empty());
    }

    #[test]
    fn the_257th_biome_is_refused_after_its_name_and_before_its_blocks() {
        let mut s = setup();
        for i in 0..256 {
            s.biome(biome(&format!("t:b{i}"), BlockId::AIR)).unwrap();
        }
        assert_eq!(
            s.biome(biome("t:last", BlockId::new(9))),
            Err(SetupError::TooManyBiomes)
        );
        assert_eq!(
            s.biome(biome("t:b0", BlockId::AIR)),
            Err(SetupError::DuplicateName("t:b0".to_owned()))
        );
        assert_eq!(
            s.biome(biome("bad", BlockId::AIR)),
            Err(SetupError::InvalidName("bad".to_owned()))
        );
        assert!(
            SetupError::TooManyBiomes.to_string().contains("256"),
            "{}",
            SetupError::TooManyBiomes
        );
    }

    /// A tree of `block`, without a crown, in `game:plains`.
    fn tree(name: &str, block: BlockId) -> TreeDef {
        TreeDef {
            name: name.to_owned(),
            trunk: block,
            height: [3, 5],
            crown: None,
            spacing: 4,
            on: Vec::new(),
            grows: vec![Growth {
                biome: "game:plains".to_owned(),
                density: 1.0,
            }],
        }
    }

    #[test]
    fn trees_are_declared_with_declared_blocks_and_any_biome() {
        let mut s = setup();
        let wood = s.block(&BlockDef::new("game:wood")).unwrap();
        let mut oak = tree("game:wood", wood);
        oak.crown = Some(Crown {
            leaves: wood,
            shape: CrownShape::Ball { radius: 3 },
        });
        oak.on = vec![wood; 16];
        // No module declared it: not an error. Numbers out of range neither.
        oak.grows = (0..64)
            .map(|i| Growth {
                biome: format!("other:b{i}"),
                density: f32::NAN,
            })
            .collect();
        oak.height = [200, 0];
        oak.spacing = 0;
        s.tree(oak).unwrap();
        // Before and without any biome, and with no biome at all.
        let mut bare = tree("game:bare", wood);
        bare.grows.clear();
        s.tree(bare).unwrap();
        let names: Vec<_> = s
            .into_declarations()
            .trees
            .into_iter()
            .map(|tree| tree.name)
            .collect();
        assert_eq!(names, ["game:wood", "game:bare"]);
    }

    #[test]
    fn a_tree_with_a_bad_name_is_refused() {
        let mut s = setup();
        let wood = s.block(&BlockDef::new("game:wood")).unwrap();
        for name in ["oak", "game:", "Game:oak", "a:b:c"] {
            assert_eq!(
                s.tree(tree(name, wood)),
                Err(SetupError::InvalidName(name.to_owned())),
                "{name:?}"
            );
        }
        let long = format!("g:{}", "a".repeat(127));
        assert_eq!(
            s.tree(tree(&long, wood)),
            Err(SetupError::InvalidName(long.clone()))
        );
        assert_eq!(
            s.tree(tree("hive:oak", wood)),
            Err(SetupError::ReservedNamespace("hive:oak".to_owned()))
        );
        s.tree(tree("game:oak", wood)).unwrap();
        assert_eq!(
            s.tree(tree("game:oak", wood)),
            Err(SetupError::DuplicateName("game:oak".to_owned()))
        );
        assert_eq!(s.into_declarations().trees.len(), 1);
    }

    #[test]
    fn a_tree_with_too_many_surfaces_or_biomes_is_refused() {
        let mut s = setup();
        let wood = s.block(&BlockDef::new("game:wood")).unwrap();
        let large = Err(SetupError::TreeTooLarge("game:oak".to_owned()));
        let mut on = tree("game:oak", wood);
        // Repeats count, and the size is checked before the blocks.
        on.on = vec![BlockId::new(9); 17];
        assert_eq!(s.tree(on), large);
        let mut grows = tree("game:oak", wood);
        grows.grows = vec![grows.grows[0].clone(); 65];
        assert_eq!(s.tree(grows), large);
        assert!(s.into_declarations().trees.is_empty());
        let text = SetupError::TreeTooLarge("game:oak".to_owned()).to_string();
        assert!(text.contains("game:oak") && text.contains("16") && text.contains("64"));
    }

    #[test]
    fn a_tree_of_a_block_not_declared_or_of_air_is_refused() {
        let mut s = setup();
        let wood = s.block(&BlockDef::new("game:wood")).unwrap();
        let unknown = Err(SetupError::UnknownBlock("game:oak".to_owned()));
        for other in [BlockId::AIR, BlockId::new(7)] {
            for field in 0..3 {
                let mut def = tree("game:oak", wood);
                let mut leaves = wood;
                def.on = vec![wood, wood];
                // A biome's bad name is seen only after the blocks.
                def.grows[0].biome = "plains".to_owned();
                *[&mut def.trunk, &mut leaves, &mut def.on[1]][field] = other;
                def.crown = Some(Crown {
                    leaves,
                    shape: CrownShape::Ball { radius: 1 },
                });
                assert_eq!(s.tree(def), unknown, "{other:?} {field}");
            }
        }
        assert!(s.into_declarations().trees.is_empty());
        let text = SetupError::UnknownBlock("game:oak".to_owned()).to_string();
        assert!(text.contains("biome or tree"), "{text}");
    }

    #[test]
    fn a_tree_naming_a_malformed_biome_is_refused() {
        let mut s = setup();
        let wood = s.block(&BlockDef::new("game:wood")).unwrap();
        for biome in ["plains", "game:Plains", ""] {
            let mut def = tree("game:oak", wood);
            def.grows.push(Growth {
                biome: biome.to_owned(),
                density: 1.0,
            });
            assert_eq!(
                s.tree(def),
                Err(SetupError::InvalidName(biome.to_owned())),
                "{biome:?}"
            );
        }
        assert!(s.into_declarations().trees.is_empty());
    }

    #[test]
    fn the_257th_tree_is_refused_after_its_name_and_before_its_size() {
        let mut s = setup();
        let wood = s.block(&BlockDef::new("game:wood")).unwrap();
        for i in 0..256 {
            s.tree(tree(&format!("t:t{i}"), wood)).unwrap();
        }
        let mut last = tree("t:last", BlockId::new(9));
        last.on = vec![wood; 17];
        assert_eq!(s.tree(last), Err(SetupError::TooManyTrees));
        assert_eq!(
            s.tree(tree("t:t0", wood)),
            Err(SetupError::DuplicateName("t:t0".to_owned()))
        );
        assert!(SetupError::TooManyTrees.to_string().contains("256"));
    }

    #[test]
    fn ids_come_in_declaration_order() {
        let mut s = setup();
        let a = s.action("game:jump", Button::Space).unwrap();
        let b = s.action("game:fire", Button::MouseLeft).unwrap();
        assert_eq!((a.index(), b.index()), (0, 1));
        let defs = s.into_declarations().actions;
        assert_eq!(defs[0].name, "game:jump");
        assert_eq!(defs[1].default, Button::MouseLeft);
    }

    #[test]
    fn tick_rate_is_as_given() {
        let rate = TickRate::new(2).unwrap();
        assert_eq!(Setup::new(rate).tick_rate(), rate);
    }

    #[test]
    fn actions_and_blocks_use_the_one_name_rule() {
        // A test of `hive` holds the rule to that of its registry; here, that every
        // kind of
        // declaration applies it.
        for name in ["jump", "Game:jump", "game:jump:high"] {
            assert_eq!(
                setup().action(name, Button::A),
                Err(SetupError::InvalidName(name.to_owned())),
                "{name:?}"
            );
            assert_eq!(
                setup().block(&BlockDef::new(name)),
                Err(SetupError::InvalidName(name.to_owned())),
                "{name:?}"
            );
        }
        assert!(setup().action("g_1:j_2", Button::A).is_ok());
    }

    #[test]
    fn a_name_cannot_be_declared_twice() {
        let mut s = setup();
        s.action("game:jump", Button::Space).unwrap();
        assert_eq!(
            s.action("game:jump", Button::A),
            Err(SetupError::DuplicateName("game:jump".to_owned()))
        );
    }

    #[test]
    fn a_default_button_cannot_be_used_twice() {
        let mut s = setup();
        s.action("game:jump", Button::Space).unwrap();
        assert_eq!(
            s.action("game:fire", Button::Space),
            Err(SetupError::DuplicateButton(Button::Space))
        );
    }

    #[test]
    fn the_257th_action_is_refused() {
        // Only 66 buttons exist, so 256 actions cannot each have their own
        // default; fill the list directly with a default no new action uses.
        let mut s = setup();
        s.declared.actions = (0..MAX_ACTIONS)
            .map(|i| ActionDef {
                name: format!("t:a{i}"),
                default: Button::B,
            })
            .collect();
        assert_eq!(
            s.action("t:last", Button::C),
            Err(SetupError::TooManyActions)
        );
    }

    #[test]
    fn param_ids_come_in_declaration_order_with_their_definitions() {
        let mut s = setup();
        let a = s.param("game:speed", 0.0..=10.0, 5.0).unwrap();
        let b = s.param("game:gravity", -2.0..=2.0, -1.0).unwrap();
        assert_eq!((a.index(), b.index()), (0, 1));
        let params = s.into_declarations().params;
        assert_eq!(
            params[1],
            ParamDef {
                name: "game:gravity".to_owned(),
                min: -2.0,
                max: 2.0,
                default: -1.0,
            }
        );
    }

    #[test]
    fn a_param_with_a_malformed_name_is_invalid() {
        for name in ["", "speed", ":speed", "game:", "Game:speed", "a:b:c"] {
            assert_eq!(
                setup().param(name, 0.0..=1.0, 0.5),
                Err(SetupError::InvalidName(name.to_owned())),
                "{name:?}"
            );
        }
    }

    #[test]
    fn a_param_with_a_bad_range_or_default_is_invalid() {
        let nan = f32::NAN;
        let inf = f32::INFINITY;
        for (min, max, default) in [
            (nan, 1.0, 0.5),
            (0.0, nan, 0.5),
            (-inf, 1.0, 0.5),
            (0.0, inf, 0.5),
            (1.0, 0.0, 0.5),
            (0.0, 1.0, nan),
            (0.0, 1.0, -0.1),
            (0.0, 1.0, 1.1),
            (0.0, 1.0, inf),
        ] {
            assert_eq!(
                setup().param("game:p", min..=max, default),
                Err(SetupError::InvalidRange("game:p".to_owned())),
                "{min} {max} {default}"
            );
        }
    }

    #[test]
    fn a_param_range_may_be_one_value_or_touch_its_default() {
        let mut s = setup();
        assert!(s.param("game:a", 2.0..=2.0, 2.0).is_ok());
        assert!(s.param("game:b", 0.0..=1.0, 0.0).is_ok());
        assert!(s.param("game:c", 0.0..=1.0, 1.0).is_ok());
    }

    #[test]
    fn params_and_actions_share_one_namespace() {
        let mut s = setup();
        s.action("game:jump", Button::Space).unwrap();
        s.param("game:speed", 0.0..=1.0, 0.5).unwrap();
        assert_eq!(
            s.param("game:jump", 0.0..=1.0, 0.5),
            Err(SetupError::DuplicateName("game:jump".to_owned()))
        );
        assert_eq!(
            s.param("game:speed", 0.0..=1.0, 0.5),
            Err(SetupError::DuplicateName("game:speed".to_owned()))
        );
        assert_eq!(
            s.action("game:speed", Button::A),
            Err(SetupError::DuplicateName("game:speed".to_owned()))
        );
    }

    #[test]
    fn the_33rd_param_is_refused_and_the_32nd_accepted() {
        let mut s = setup();
        for i in 0..MAX_PARAMS - 1 {
            s.param(&format!("t:p{i}"), 0.0..=1.0, 0.5).unwrap();
        }
        assert_eq!(s.param("t:last", 0.0..=1.0, 0.5).unwrap().index(), 31);
        assert_eq!(
            s.param("t:extra", 0.0..=1.0, 0.5),
            Err(SetupError::TooManyParams)
        );
    }

    #[test]
    fn the_checks_run_in_the_documented_order() {
        let mut s = setup();
        s.param("game:p", 0.0..=1.0, 0.5).unwrap();
        // A bad name beats a bad range, a bad range beats a duplicate name.
        assert_eq!(
            s.param("bad", 1.0..=0.0, 0.5),
            Err(SetupError::InvalidName("bad".to_owned()))
        );
        assert_eq!(
            s.param("game:p", 1.0..=0.0, 0.5),
            Err(SetupError::InvalidRange("game:p".to_owned()))
        );
    }

    #[test]
    fn the_256th_action_is_accepted() {
        let mut s = setup();
        // As above: fill the list directly.
        s.declared.actions = (0..MAX_ACTIONS - 1)
            .map(|i| ActionDef {
                name: format!("t:a{i}"),
                default: Button::B,
            })
            .collect();
        assert_eq!(s.action("t:last", Button::C).unwrap().index(), 255);
    }

    #[test]
    fn block_ids_come_in_declaration_order_from_1() {
        let mut s = setup();
        let mut red = BlockDef::new("game:red");
        red.color = Color {
            r: 1.0,
            g: 0.0,
            b: 0.0,
        };
        let a = s.block(&red).unwrap();
        let b = s.block(&BlockDef::new("game:white")).unwrap();
        assert_eq!((a.index(), b.index()), (1, 2));
        let blocks = s.into_declarations().blocks;
        // `hive:air` is not declared: the block of id `n` is the entry `n - 1`.
        assert_eq!(blocks, [red, BlockDef::new("game:white")]);
    }

    #[test]
    fn a_block_def_is_opaque_by_default_and_what_was_declared_is_kept() {
        assert!(BlockDef::new("game:stone").opaque);
        let mut s = setup();
        s.block(&BlockDef::new("game:solid")).unwrap();
        let mut glass = BlockDef::new("game:glass");
        glass.opaque = false;
        s.block(&glass).unwrap();
        let blocks = s.into_declarations().blocks;
        assert!(blocks[0].opaque);
        assert!(!blocks[1].opaque);
    }

    #[test]
    fn a_block_may_share_its_name_with_an_action_or_a_parameter() {
        let mut s = setup();
        s.action("game:jump", Button::Space).unwrap();
        s.param("game:speed", 0.0..=1.0, 0.5).unwrap();
        assert!(s.block(&BlockDef::new("game:jump")).is_ok());
        assert!(s.block(&BlockDef::new("game:speed")).is_ok());
        // ...and the other way round.
        s.block(&BlockDef::new("game:stone")).unwrap();
        s.block(&BlockDef::new("game:dirt")).unwrap();
        assert!(s.action("game:stone", Button::A).is_ok());
        assert!(s.param("game:dirt", 0.0..=1.0, 0.5).is_ok());
    }

    #[test]
    fn hive_air_is_reserved_and_a_repeated_block_is_a_duplicate() {
        let mut s = setup();
        assert_eq!(
            s.block(&BlockDef::new("hive:air")),
            Err(SetupError::ReservedNamespace("hive:air".to_owned()))
        );
        assert_eq!(
            s.block(&BlockDef::new("hive:stone")),
            Err(SetupError::ReservedNamespace("hive:stone".to_owned()))
        );
        s.block(&BlockDef::new("game:stone")).unwrap();
        assert_eq!(
            s.block(&BlockDef::new("game:stone")),
            Err(SetupError::DuplicateName("game:stone".to_owned()))
        );
        // A failed declaration takes no id.
        assert_eq!(s.block(&BlockDef::new("game:dirt")).unwrap().index(), 2);
    }

    #[test]
    fn the_65536th_block_is_refused_with_too_many_blocks() {
        let mut s = setup();
        for i in 0..65_535 {
            s.block(&BlockDef::new(format!("t:b{i}"))).unwrap();
        }
        assert_eq!(
            s.block(&BlockDef::new("t:extra")),
            Err(SetupError::TooManyBlocks)
        );
    }

    fn texture(name: &str) -> TextureDef {
        TextureDef {
            name: name.to_owned(),
            // `Setup` never looks at the picture.
            png: name.as_bytes().to_vec(),
            path: None,
        }
    }

    #[test]
    fn texture_ids_come_in_declaration_order_and_the_definitions_are_kept() {
        let mut s = setup();
        let mut defs = [texture("game:stone"), texture("game:dirt")];
        defs[1].path = Some("no/such/file.png".to_owned());
        let a = s.texture(&defs[0]).unwrap();
        let b = s.texture(&defs[1]).unwrap();
        assert_eq!((a.index(), b.index()), (0, 1));
        assert_eq!(s.into_declarations().textures, defs);
    }

    #[test]
    fn a_refused_texture_is_not_declared() {
        let mut s = setup();
        s.texture(&texture("game:stone")).unwrap();
        for (name, error) in [
            ("stone", SetupError::InvalidName("stone".to_owned())),
            (
                "hive:stone",
                SetupError::ReservedNamespace("hive:stone".to_owned()),
            ),
            (
                "game:stone",
                SetupError::DuplicateName("game:stone".to_owned()),
            ),
        ] {
            assert_eq!(s.texture(&texture(name)), Err(error), "{name:?}");
        }
        assert_eq!(s.texture(&texture("game:dirt")).unwrap().index(), 1);
        assert_eq!(s.into_declarations().textures.len(), 2);
    }

    #[test]
    fn a_texture_may_share_its_name_with_any_other_kind() {
        let mut s = setup();
        s.action("game:a", Button::Space).unwrap();
        s.param("game:p", 0.0..=1.0, 0.5).unwrap();
        s.block(&BlockDef::new("game:b")).unwrap();
        for name in ["game:a", "game:p", "game:b"] {
            assert!(s.texture(&texture(name)).is_ok(), "{name:?}");
        }
        assert!(s.block(&BlockDef::new("game:a")).is_ok());
    }

    #[test]
    fn the_257th_texture_is_refused() {
        let mut s = setup();
        for i in 0..MAX_TEXTURES {
            s.texture(&texture(&format!("t:t{i}"))).unwrap();
        }
        assert_eq!(
            s.texture(&texture("t:extra")),
            Err(SetupError::TooManyTextures)
        );
        assert_eq!(s.into_declarations().textures.len(), MAX_TEXTURES);
    }

    #[test]
    fn a_block_keeps_its_textures_and_is_refused_one_of_another_setup() {
        let mut other = setup();
        other.texture(&texture("game:a")).unwrap();
        let foreign = other.texture(&texture("game:b")).unwrap();

        let mut s = setup();
        let own = s.texture(&texture("game:stone")).unwrap();
        let mut block = BlockDef::new("game:stone");
        assert_eq!(block.textures, None);
        let mut faces = BlockTextures::all(own);
        faces.neg_z = foreign;
        block.textures = Some(faces);
        assert_eq!(
            s.block(&block),
            Err(SetupError::UnknownTexture("game:stone".to_owned()))
        );
        block.textures = Some(BlockTextures::all(own));
        let id = s.block(&block).unwrap();
        // The refused declaration took no id.
        assert_eq!(id.index(), 1);
        assert_eq!(s.into_declarations().blocks, [block]);
    }

    #[test]
    fn the_texture_errors_say_what_is_wrong() {
        let message = |error: SetupError| error.to_string();
        assert_eq!(
            message(SetupError::UnknownTexture("game:stone".to_owned())),
            "block \"game:stone\" names a texture that was not declared"
        );
        assert_eq!(
            message(SetupError::TooManyTextures),
            "more than 256 textures declared"
        );
        let duplicate = message(SetupError::DuplicateName("game:stone".to_owned()));
        assert!(duplicate.contains("textures"), "{duplicate}");
    }

    fn sound(name: &str) -> SoundDef {
        SoundDef {
            name: name.to_owned(),
            // `Setup` never looks at the file.
            wav: name.as_bytes().to_vec(),
        }
    }

    #[test]
    fn sound_ids_come_in_declaration_order_and_the_definitions_are_kept() {
        let mut s = setup();
        let defs = [sound("game:step"), sound("game:break")];
        let a = s.sound(&defs[0]).unwrap();
        let b = s.sound(&defs[1]).unwrap();
        assert_eq!((a.index(), b.index()), (0, 1));
        assert_eq!(s.into_declarations().sounds, defs);
    }

    #[test]
    fn a_refused_sound_is_not_declared() {
        let mut s = setup();
        s.sound(&sound("game:step")).unwrap();
        for (name, error) in [
            ("step", SetupError::InvalidName("step".to_owned())),
            ("game:a:b", SetupError::InvalidName("game:a:b".to_owned())),
            (
                "hive:step",
                SetupError::ReservedNamespace("hive:step".to_owned()),
            ),
            (
                "game:step",
                SetupError::DuplicateName("game:step".to_owned()),
            ),
        ] {
            assert_eq!(s.sound(&sound(name)), Err(error), "{name:?}");
        }
        assert_eq!(s.sound(&sound("game:break")).unwrap().index(), 1);
        assert_eq!(s.into_declarations().sounds.len(), 2);
    }

    #[test]
    fn a_sound_may_share_its_name_with_any_other_kind() {
        let mut s = setup();
        s.action("game:a", Button::Space).unwrap();
        s.param("game:p", 0.0..=1.0, 0.5).unwrap();
        s.block(&BlockDef::new("game:b")).unwrap();
        s.texture(&texture("game:t")).unwrap();
        for name in ["game:a", "game:p", "game:b", "game:t"] {
            assert!(s.sound(&sound(name)).is_ok(), "{name:?}");
        }
        assert!(s.texture(&texture("game:a")).is_ok());
        assert!(s.block(&BlockDef::new("game:t")).is_ok());
    }

    #[test]
    fn the_1025th_sound_is_refused() {
        let mut s = setup();
        for i in 0..MAX_SOUNDS {
            s.sound(&sound(&format!("t:s{i}"))).unwrap();
        }
        assert_eq!(s.sound(&sound("t:extra")), Err(SetupError::TooManySounds));
        assert_eq!(
            SetupError::TooManySounds.to_string(),
            "more than 1024 sounds declared"
        );
        assert_eq!(s.into_declarations().sounds.len(), MAX_SOUNDS);
    }

    fn known(blocks: &[&str], textures: &[&str]) -> Setup {
        let names = |names: &[&str]| names.iter().map(|&name| name.to_owned()).collect();
        Setup::with_known(
            TickRate::DEFAULT,
            &KnownNames {
                blocks: names(blocks),
                textures: names(textures),
            },
        )
    }

    #[test]
    fn a_known_name_keeps_its_id_and_a_new_one_takes_the_next_free() {
        let mut s = known(&["t:a", "t:b", "t:c"], &["t:x", "t:y"]);
        // Reordered, one new among them, one gone.
        let textures = ["t:new", "t:y"].map(|name| s.texture(&texture(name)).unwrap().index());
        assert_eq!(textures, [2, 1]);
        let blocks =
            ["t:c", "t:d", "t:a", "t:e"].map(|name| s.block(&BlockDef::new(name)).unwrap().index());
        assert_eq!(blocks, [3, 4, 1, 5]);
        // Declared twice, a known name is a duplicate as any other.
        assert_eq!(
            s.block(&BlockDef::new("t:a")),
            Err(SetupError::DuplicateName("t:a".to_owned()))
        );
    }

    #[test]
    fn a_block_may_name_only_the_textures_declared_again() {
        let mut s = known(&[], &["t:x", "t:y"]);
        s.texture(&texture("t:y")).unwrap();
        let mut block = BlockDef::new("t:a");
        block.textures = Some(BlockTextures::all(TextureId::new(0)));
        assert_eq!(
            s.block(&block),
            Err(SetupError::UnknownTexture("t:a".to_owned()))
        );
        block.textures = Some(BlockTextures::all(TextureId::new(1)));
        // The refused one took no id.
        assert_eq!(s.block(&block).unwrap().index(), 1);
    }

    #[test]
    fn known_names_count_in_the_limits() {
        let names: Vec<String> = (0..MAX_TEXTURES).map(|i| format!("t:t{i}")).collect();
        let textures: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut s = known(&[], &textures);
        assert_eq!(
            s.texture(&texture("t:new")),
            Err(SetupError::TooManyTextures)
        );
        assert_eq!(s.texture(&texture("t:t255")).unwrap().index(), 255);

        let names: Vec<String> = (0..65_535).map(|i| format!("t:b{i}")).collect();
        let blocks: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut s = known(&blocks, &[]);
        assert_eq!(
            s.block(&BlockDef::new("t:new")),
            Err(SetupError::TooManyBlocks)
        );
        assert_eq!(s.block(&BlockDef::new("t:b65534")).unwrap().index(), 65_535);
    }

    #[test]
    fn the_texture_macro_embeds_the_file_and_names_its_path() {
        // Any file of this crate will do: the macro does not read it as a PNG.
        let def = crate::texture!("game:manifest", "Cargo.toml");
        assert_eq!(def.name, "game:manifest");
        assert_eq!(def.png, include_bytes!("../Cargo.toml"));
        // Only a debug build names it.
        assert_eq!(def.path.is_some(), cfg!(debug_assertions));
        if let Some(path) = def.path {
            assert_eq!(std::fs::read(path).unwrap(), def.png);
        }
    }
}
