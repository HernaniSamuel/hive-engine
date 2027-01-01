//! Swapping the module of a hosted game between two ticks (ADR 0036): the half
//! that can fail makes a [`Reload`] beside the running game, and the half that
//! cannot puts it in.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use hive_api::{BiomeDef, KnownNames, StageDef, TreeDef};
use hive_world::RegistryBuilder;

use super::Simulation;
use crate::convert;
use crate::program::Run;
use crate::stages::StageCode;
use crate::{
    ActionDef, GameFault, Module, ModuleGame, ParamDef, RestoreError, SoundDef, TextureDef,
};

/// Why [`Runner::reload`](crate::Runner::reload) kept the old module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReloadError {
    /// The new module failed as it started: it cannot be instantiated, it
    /// panicked, or what it declares is refused.
    Fault(GameFault),
    /// The new module could not take back the game's state
    /// ([`Game::restore`](crate::Game::restore)).
    Game(RestoreError),
}

impl fmt::Display for ReloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fault(fault) => write!(f, "the new module failed: {fault}"),
            Self::Game(error) => {
                write!(f, "the new module could not restore the state: {error}")
            }
        }
    }
}

impl std::error::Error for ReloadError {}

impl From<GameFault> for ReloadError {
    fn from(fault: GameFault) -> Self {
        Self::Fault(fault)
    }
}

/// A new module started over the state of the running one, not yet in its
/// place. It fits the world it was made for only until the next tick.
#[derive(Debug)]
pub(crate) struct Reload {
    game: ModuleGame,
    blocks: RegistryBuilder,
    pub(crate) actions: Vec<ActionDef>,
    pub(crate) params: Vec<ParamDef>,
    /// By id: the old textures, redeclared or not, and then the new ones.
    textures: Vec<TextureDef>,
    /// The ids of the textures the new module no longer declares.
    dropped_textures: Vec<usize>,
    sounds: Vec<SoundDef>,
    /// The new module's biomes and trees, which the world keeps.
    biomes: Vec<BiomeDef>,
    trees: Vec<TreeDef>,
    /// Its stages of generation, and their code if it declared any.
    stages: Vec<StageDef>,
    stage_code: Option<StageCode>,
    /// The new module's own state, to continue from if it fails.
    state: Vec<u8>,
}

// What the client checks between the halves.
#[cfg_attr(not(feature = "client"), allow(dead_code))]
impl Reload {
    /// The textures the world will have, by id.
    pub(crate) fn textures(&self) -> &[TextureDef] {
        &self.textures
    }

    /// The ids in [`textures`](Self::textures) of those the new module no
    /// longer declares.
    pub(crate) fn dropped_textures(&self) -> &[usize] {
        &self.dropped_textures
    }

    /// The new module's sounds, by id.
    pub(crate) fn sounds(&self) -> &[SoundDef] {
        &self.sounds
    }
}

/// `old`, which keeps its ids, with each texture as `declared` has it now, and
/// then those only `declared` has, in its order: the ids
/// [`Setup`](crate::Setup) gives them.
fn textures_by_id(old: &[TextureDef], declared: Vec<TextureDef>) -> Vec<TextureDef> {
    let mut textures = old.to_vec();
    let ids: BTreeMap<&str, usize> = old
        .iter()
        .enumerate()
        .map(|(id, texture)| (texture.name.as_str(), id))
        .collect();
    for texture in declared {
        match ids.get(texture.name.as_str()) {
            Some(&id) => textures[id] = texture,
            None => textures.push(texture),
        }
    }
    textures
}

impl Simulation<ModuleGame> {
    /// Takes the old game's state (unless it is paused, when the last one
    /// stands) and starts `module` over it. Nothing of the running game
    /// changes, but a fault of the old one as it saves pauses it.
    pub(crate) fn prepare_reload(&mut self, module: &Module) -> Result<Reload, ReloadError> {
        if self.fault().is_none() {
            self.take_state();
        }
        let mut game =
            ModuleGame::new(module, self.game.options().clone()).map_err(GameFault::Module)?;
        let known = KnownNames {
            blocks: self.world.block_names(),
            textures: self.textures.iter().map(|t| t.name.clone()).collect(),
        };
        let declared = game.start(self.rate, &known)?;
        let stage_code = game.stage_code(&declared)?;
        let blocks = convert::registry(&known, &declared.textures, &declared.blocks)
            .map_err(GameFault::Setup)?;
        game.give_state(&self.state)?.map_err(ReloadError::Game)?;
        let mut state = Vec::new();
        game.start_state(&mut state)?;
        let kept: BTreeSet<&str> = declared.textures.iter().map(|t| &*t.name).collect();
        let dropped_textures = (0..)
            .zip(&self.textures)
            .filter(|(_, texture)| !kept.contains(&*texture.name))
            .map(|(id, _)| id)
            .collect();
        Ok(Reload {
            game,
            blocks,
            actions: declared.actions,
            params: declared.params,
            textures: textures_by_id(&self.textures, declared.textures),
            dropped_textures,
            sounds: declared.sounds,
            biomes: declared.biomes,
            trees: declared.trees,
            stages: declared.stages,
            stage_code,
            state,
        })
    }

    /// Puts `reload` in the place of the game. It cannot fail.
    ///
    /// What the old module's stages made is made again by the new one's, from
    /// here on, whatever the new module asks for in its first tick, if it
    /// declares the same stages (ADR 0057). One that had failed no longer pauses
    /// the game.
    pub(crate) fn commit_reload(&mut self, reload: Reload) {
        self.world.reload(
            reload.blocks.build(),
            reload.sounds.len(),
            &reload.biomes,
            &reload.trees,
        );
        self.world
            .set_stages(reload.stages, reload.stage_code, &self.jobs);
        self.game = reload.game;
        self.actions = reload.actions;
        self.params = reload.params;
        self.textures = reload.textures;
        self.sounds = reload.sounds;
        self.state = reload.state;
        self.ticks_since_state = 0;
        self.fault = OnceCell::new();
    }

    /// Changes the options the next module is given.
    #[cfg(test)]
    pub(crate) fn set_options(&mut self, options: crate::Options) {
        self.game.set_options(options);
    }
}
