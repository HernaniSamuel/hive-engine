//! What a game declares before its first tick: its actions, parameters,
//! textures, blocks and sounds.

use std::fmt;
use std::ops::RangeInclusive;

use hive_persistence::SaveError;
use hive_world::{
    BlockId, BlockProperties, BlockRegistry, BlockTextures, MAX_TEXTURES, RegistryBuilder,
    RegistryError, TextureId, is_valid_name,
};

use crate::input::{ActionId, Button, MAX_ACTIONS};
use crate::param::{MAX_PARAMS, ParamDef, ParamId};
use crate::sound::{MAX_SOUNDS, SoundDef, SoundId};
use crate::{Color, TickRate};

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
/// [`texture!`](crate::texture) builds one from a file of the game's crate.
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
    /// drawn with, and every block while textures are off.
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
    /// `[a-z0-9_]`.
    InvalidName(String),
    /// A declaration of this kind has the name already: actions and parameters
    /// share one namespace; blocks, textures and sounds each have their own
    /// (ADR 0012, 0027).
    DuplicateName(String),
    /// The name of a block, a texture or a sound is in the `hive` namespace,
    /// which is the engine's.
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
}

impl fmt::Display for SetupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidName(name) => write!(
                f,
                "invalid name {name:?}: expected `namespace:name`, \
                 both parts non-empty and made of a-z, 0-9 and _"
            ),
            Self::DuplicateName(name) => {
                write!(
                    f,
                    "{name:?} is declared twice (actions and parameters share names, \
                     blocks, textures and sounds each have their own)"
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
        }
    }
}

impl std::error::Error for SetupError {}

/// The engine's side of [`Game::init`](crate::Game::init): where a game
/// declares its actions, parameters, textures, blocks and sounds and learns
/// the tick rate.
#[derive(Debug)]
pub struct Setup {
    tick_rate: TickRate,
    actions: Vec<ActionDef>,
    params: Vec<ParamDef>,
    /// The texture definitions by [`TextureId`]: the registry in `blocks`
    /// holds their names, and this their pictures, which it does not know of.
    textures: Vec<TextureDef>,
    blocks: RegistryBuilder,
    /// The sounds by [`SoundId`]. The world stores nothing about sounds, so
    /// their names are here and not in the registry of `hive-world`.
    sounds: Vec<SoundDef>,
}

impl Setup {
    pub(crate) fn new(tick_rate: TickRate) -> Self {
        Self {
            tick_rate,
            actions: Vec::new(),
            params: Vec::new(),
            textures: Vec::new(),
            blocks: RegistryBuilder::new(),
            sounds: Vec::new(),
        }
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
        if self.actions.iter().any(|a| a.default == default) {
            return Err(SetupError::DuplicateButton(default));
        }
        let Ok(index) = u8::try_from(self.actions.len()) else {
            return Err(SetupError::TooManyActions);
        };
        self.actions.push(ActionDef {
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
        let index = u8::try_from(self.params.len())
            .ok()
            .filter(|&index| usize::from(index) < MAX_PARAMS)
            .ok_or(SetupError::TooManyParams)?;
        self.params.push(ParamDef {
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
    /// Handles come in declaration order, from 0. Textures have their own
    /// names: one may share its name with a block, an action or a parameter.
    /// The picture is not decoded here (see [`TextureDef`]).
    ///
    /// # Errors
    ///
    /// [`SetupError::InvalidName`] if the name is malformed,
    /// [`SetupError::ReservedNamespace`] if it is in the `hive` namespace,
    /// [`SetupError::DuplicateName`] if a texture has it already,
    /// [`SetupError::TooManyTextures`] past 256 textures. They are checked in
    /// that order.
    pub fn texture(&mut self, def: &TextureDef) -> Result<TextureId, SetupError> {
        let id = self
            .blocks
            .register_texture(&def.name)
            .map_err(setup_error)?;
        self.textures.push(def.clone());
        Ok(id)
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
        if !is_valid_name(name) {
            return Err(SetupError::InvalidName(name.to_owned()));
        }
        // `is_valid_name` guarantees the one `:`.
        if name.starts_with("hive:") {
            return Err(SetupError::ReservedNamespace(name.to_owned()));
        }
        if self.sounds.iter().any(|sound| sound.name == name) {
            return Err(SetupError::DuplicateName(name.to_owned()));
        }
        let index = u16::try_from(self.sounds.len())
            .ok()
            .filter(|&index| usize::from(index) < MAX_SOUNDS)
            .ok_or(SetupError::TooManySounds)?;
        self.sounds.push(def.clone());
        Ok(SoundId::new(index))
    }

    /// Declares a block (ADR 0012) and returns its handle.
    ///
    /// Ids come in declaration order, from 1: 0 is `hive:air`, which every
    /// game has and no game declares. Blocks have their own names: one may
    /// share its name with an action or a parameter. After `init` the blocks
    /// are frozen, once those a save names and the game did not declare are
    /// added ([`Runner::open`](crate::Runner::open)).
    ///
    /// # Errors
    ///
    /// [`SetupError::InvalidName`] if the name is malformed,
    /// [`SetupError::ReservedNamespace`] if it is in the `hive` namespace,
    /// [`SetupError::DuplicateName`] if a block has it already,
    /// [`SetupError::TooManyBlocks`] past 65 535 blocks,
    /// [`SetupError::UnknownTexture`] if a face has an id past the textures
    /// declared here (an id of another `Setup` below that count passes: it is
    /// only a number). They are checked in that order.
    pub fn block(&mut self, def: &BlockDef) -> Result<BlockId, SetupError> {
        let properties = BlockProperties {
            color: [def.color.r, def.color.g, def.color.b],
            opaque: def.opaque,
            textures: def.textures,
        };
        self.blocks
            .register(&def.name, properties)
            .map_err(setup_error)
    }

    /// Declares, after the game's blocks and in the order given, a block for
    /// each name of `saved` that the game did not declare, so that a save that
    /// holds it keeps it (ADR 0030): solid magenta, without textures. The ids
    /// of the game's blocks do not change. `saved` must hold block names only,
    /// as [`Save::block_names`](hive_persistence::Save::block_names) does.
    ///
    /// # Errors
    ///
    /// [`SaveError::TooManyBlocks`] if they do not all fit.
    pub(crate) fn add_saved_blocks<'a>(
        &mut self,
        saved: impl IntoIterator<Item = &'a str>,
    ) -> Result<(), SaveError> {
        let missing = BlockProperties {
            color: [1.0, 0.0, 1.0],
            opaque: true,
            textures: None,
        };
        for name in saved {
            // Every registry has it, and its namespace would be refused.
            if name == "hive:air" {
                continue;
            }
            match self.blocks.register(name, missing) {
                Ok(_) | Err(RegistryError::DuplicateName(_)) => {}
                // A save's names are well formed, and there are no textures,
                // so this is `TooManyBlocks`.
                Err(_) => return Err(SaveError::TooManyBlocks),
            }
        }
        Ok(())
    }

    /// Whether an action or a parameter already has `name`.
    fn is_declared(&self, name: &str) -> bool {
        self.actions.iter().any(|a| a.name == name) || self.params.iter().any(|p| p.name == name)
    }

    /// What `init` declared, with the blocks frozen into a registry.
    pub(crate) fn into_parts(self) -> Declared {
        Declared {
            actions: self.actions,
            params: self.params,
            textures: self.textures,
            blocks: self.blocks.build(),
            sounds: self.sounds,
        }
    }
}

/// What a game declared, as [`Setup::into_parts`] hands it to the simulation.
pub(crate) struct Declared {
    pub(crate) actions: Vec<ActionDef>,
    pub(crate) params: Vec<ParamDef>,
    pub(crate) textures: Vec<TextureDef>,
    pub(crate) blocks: BlockRegistry,
    pub(crate) sounds: Vec<SoundDef>,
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
    use super::*;

    fn setup() -> Setup {
        Setup::new(TickRate::DEFAULT)
    }

    #[test]
    fn ids_come_in_declaration_order() {
        let mut s = setup();
        let a = s.action("game:jump", Button::Space).unwrap();
        let b = s.action("game:fire", Button::MouseLeft).unwrap();
        assert_eq!((a.index(), b.index()), (0, 1));
        let defs = s.into_parts().actions;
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
        // The rule's cases are tested in `hive-world`; here, that every kind of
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
        s.actions = (0..MAX_ACTIONS)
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
        let params = s.into_parts().params;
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
        s.actions = (0..MAX_ACTIONS - 1)
            .map(|i| ActionDef {
                name: format!("t:a{i}"),
                default: Button::B,
            })
            .collect();
        assert_eq!(s.action("t:last", Button::C).unwrap().index(), 255);
    }

    #[test]
    fn block_ids_come_in_declaration_order_from_1_with_their_colors() {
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
        let registry = s.into_parts().blocks;
        assert_eq!(registry.len(), 3);
        assert_eq!(registry.id("game:white"), Some(b));
        let bits = |id| registry.properties(id).unwrap().color.map(f32::to_bits);
        assert_eq!(bits(a), [1.0_f32, 0.0, 0.0].map(f32::to_bits));
        assert_eq!(bits(b), [1.0_f32; 3].map(f32::to_bits));
    }

    #[test]
    fn a_block_def_is_opaque_by_default_and_the_registry_keeps_what_was_declared() {
        assert!(BlockDef::new("game:stone").opaque);
        let mut s = setup();
        let solid = s.block(&BlockDef::new("game:solid")).unwrap();
        let mut glass = BlockDef::new("game:glass");
        glass.opaque = false;
        let glass = s.block(&glass).unwrap();
        let registry = s.into_parts().blocks;
        assert!(registry.properties(solid).unwrap().opaque);
        assert!(!registry.properties(glass).unwrap().opaque);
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

    #[test]
    fn saved_blocks_the_game_lacks_come_after_its_own_and_must_fit() {
        let mut s = setup();
        let stone = s.block(&BlockDef::new("test:stone")).unwrap();
        s.add_saved_blocks(["hive:air", "test:gone", "test:stone"])
            .unwrap();
        let registry = s.into_parts().blocks;
        assert_eq!(registry.id("test:stone"), Some(stone));
        assert_eq!(registry.len(), 3);
        let gone = registry.id("test:gone").unwrap();
        let properties = registry.properties(gone).unwrap();
        assert_eq!(
            properties.color.map(f32::to_bits),
            [1.0_f32, 0.0, 1.0].map(f32::to_bits)
        );
        assert!(properties.opaque && properties.textures.is_none());

        let mut full = setup();
        for i in 0..u16::MAX {
            full.block(&BlockDef::new(format!("test:b{i}"))).unwrap();
        }
        // Names it has need no room.
        assert_eq!(full.add_saved_blocks(["test:b0"]), Ok(()));
        assert_eq!(
            full.add_saved_blocks(["test:gone"]),
            Err(SaveError::TooManyBlocks)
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
        assert_eq!(s.into_parts().textures, defs);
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
        assert_eq!(s.into_parts().textures.len(), 2);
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
        assert_eq!(s.into_parts().textures.len(), MAX_TEXTURES);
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
        let registry = s.into_parts().blocks;
        assert_eq!(registry.properties(id).unwrap().textures, block.textures);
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
        assert_eq!(s.into_parts().sounds, defs);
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
        assert_eq!(s.into_parts().sounds.len(), 2);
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
        assert_eq!(s.into_parts().sounds.len(), MAX_SOUNDS);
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
