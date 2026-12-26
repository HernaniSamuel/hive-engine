//! The window's side of a hosted game (ADR 0036): [`run_module`](crate::run_module)
//! takes [`ModuleUpdate`]s at the start of a frame, swaps the game's module
//! between two ticks with the textures and sounds it brings, and keeps the
//! [`GameStatus`] the panel's group `game` shows.
//!
//! It touches no window, so the tests drive it without one.

use std::sync::mpsc::Receiver;

use hive_assets::TextureArray;
use hive_diagnostics::Stopwatch;
use hive_platform::time::Instant;
use hive_render::Renderer;

use super::audio::{self, Audio};
use super::devices::Devices;
use super::textures;
use crate::{GameFault, Module, ModuleGame, Program, Runner};

/// What whoever builds a game's module tells [`run_module`](crate::run_module).
#[derive(Debug)]
pub enum ModuleUpdate {
    /// A new module is being built.
    Building,
    /// This module was built, to take the place of the running one.
    Ready(Module),
    /// The build failed, for this reason: the running module goes on.
    Failed(String),
}

/// What the panel's group `game` says of a hosted game: the last thing that
/// happened to its module.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum GameStatus {
    /// The game runs as it started.
    #[default]
    Running,
    /// A new module is being built.
    Building,
    /// A new module took the place of the old one.
    Reloaded,
    /// A new module did not build, or was refused, for this reason. The panel
    /// shows it in red.
    Failed(String),
    /// The module failed and the game is paused, for this reason. The panel
    /// shows it in red.
    Paused(String),
}

/// The modules a hosted window game is sent, and what became of them.
#[derive(Debug)]
pub(super) struct Modules {
    updates: Receiver<ModuleUpdate>,
    status: GameStatus,
    /// The running module's fault is already in `status`, so that it does not
    /// hide what arrived after it.
    fault_seen: bool,
    /// When the build under way was announced.
    building_since: Option<Instant>,
}

impl Modules {
    pub(super) fn new(updates: Receiver<ModuleUpdate>) -> Self {
        Self {
            updates,
            status: GameStatus::Running,
            fault_seen: false,
            building_since: None,
        }
    }

    pub(super) fn status(&self) -> &GameStatus {
        &self.status
    }

    /// Follows the updates that arrived since the last call, oldest first,
    /// swapping the module of `runner` for each one that is ready. A swap
    /// replaces `textures`, uploads them to `renderer` if there is one, and
    /// gives `audio` the new sounds; a refused one leaves all of it as it was.
    /// Each outcome is logged. Returns whether a module took the old one's
    /// place, for the caller to time the whole frame that holds the swap:
    /// what follows it, the chunks' meshes among it, is not in the time logged
    /// here.
    ///
    /// Call it between ticks.
    pub(super) fn take<D: Devices>(
        &mut self,
        now: Instant,
        runner: &mut Runner<ModuleGame>,
        textures: &mut TextureArray,
        audio: &mut Audio<D>,
        mut renderer: Option<&mut Renderer>,
    ) -> bool {
        let mut swapped = false;
        while let Ok(update) = self.updates.try_recv() {
            match update {
                ModuleUpdate::Building => {
                    self.building_since = Some(now);
                    self.status = GameStatus::Building;
                }
                ModuleUpdate::Failed(why) => {
                    log::error!("the game's module was not built: {why}");
                    self.building_since = None;
                    self.status = GameStatus::Failed(why);
                }
                ModuleUpdate::Ready(module) => {
                    let stopwatch = Stopwatch::start();
                    let result = swap(runner, &module, textures, audio);
                    let built = self.building_since.take();
                    match result {
                        Ok(()) => {
                            if let Some(renderer) = renderer.as_deref_mut() {
                                renderer.set_block_textures(textures);
                            }
                            let held = stopwatch.elapsed();
                            let since = built.map_or_else(String::new, |start| {
                                let time = Instant::now().saturating_duration_since(start);
                                format!(", {:.2} s after its build began", time.as_secs_f64())
                            });
                            log::info!(
                                "the game's module was swapped in {:.1} ms{since}",
                                held.as_secs_f64() * 1000.0
                            );
                            self.fault_seen = false;
                            self.status = GameStatus::Reloaded;
                            swapped = true;
                        }
                        Err(why) => {
                            log::error!("the game's module was not swapped: {why}");
                            // The old module may have failed as its state was
                            // saved for the new one. Seen here, it does not
                            // take the place of why the new one was refused.
                            self.observe(runner.fault());
                            self.status = GameStatus::Failed(why);
                        }
                    }
                }
            }
        }
        swapped
    }

    /// Follows the running game's fault ([`Runner::fault`]): a new one is
    /// logged and becomes the status.
    pub(super) fn observe(&mut self, fault: Option<&GameFault>) {
        match fault {
            Some(fault) if !self.fault_seen => {
                log::error!("the game is paused: {fault}");
                self.status = GameStatus::Paused(fault.to_string());
                self.fault_seen = true;
            }
            Some(_) => {}
            None => self.fault_seen = false,
        }
    }
}

/// [`Runner::reload`] with the textures and sounds of the new module decoded
/// between its halves, so that a bad one refuses the module.
fn swap<D: Devices>(
    runner: &mut Runner<ModuleGame>,
    module: &Module,
    textures: &mut TextureArray,
    audio: &mut Audio<D>,
) -> Result<(), String> {
    let reload = runner
        .prepare_reload(module)
        .map_err(|error| error.to_string())?;
    let array = textures::decode_reload(
        reload.textures(),
        reload.dropped_textures(),
        textures.side(),
    )
    .map_err(|(name, error)| format!("the texture {name:?} cannot be used: {error}"))?;
    let clips = audio::decode(reload.sounds())
        .map_err(|(name, error)| format!("the sound {name:?} cannot be used: {error}"))?;
    runner.commit_reload(reload);
    *textures = array;
    audio.replace_clips(clips);
    Ok(())
}

/// The [`Modules`] of an app that runs `P`, which is only ever
/// [`ModuleGame`]: the app's loop is generic over the game, so it is told how
/// to see its runner as a hosted one.
pub(super) struct Hosting<P: Program> {
    pub(super) modules: Modules,
    pub(super) hosted: fn(&mut Runner<P>) -> &mut Runner<ModuleGame>,
}

#[cfg(test)]
mod tests;
