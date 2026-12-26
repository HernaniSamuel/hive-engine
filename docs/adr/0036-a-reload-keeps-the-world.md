# 0036. A reload keeps the world, and names keep their ids

Status: Accepted
Date: 2026-12-25

Amends 0012, 0016 and 0032.

## Context

ADR 0003 swaps a game's module between two ticks. The new code may declare other
blocks, textures, sounds, actions and parameters. The loaded chunks hold the block
ids of the old declarations, given in order of declaration, and ADR 0012 leaves to
M12 what happens to them. The new code may also be broken, in `init`, in `restore`
or later in a tick.

## Decision

**The world stays in memory.** A reload saves the old module's state
(`Game::save`), starts the new one, runs `init` and gives it the state
(`Game::restore`). Only when all of it has worked does the new module take over;
otherwise the old one goes on, and the panel and the log say why.

- **Blocks keep their ids by name.** `init` gets the names the world already knows:
  a block declared again has its old id with its new properties, a new one takes the
  next free id, and one no longer declared stays as solid magenta (ADR 0030). So the
  registry of ADR 0012 is still fixed during ticks, but a reload replaces it. Chunks,
  edits and terrain stay valid. If the look of a known block changed, the meshes are
  made again in the background, the old ones being drawn until then.
- **Textures keep their ids by name** too, so the old meshes show the right pictures
  meanwhile. One no longer declared keeps its layer until the game closes, as solid
  magenta if the new textures have another size. It counts in the 256 of ADR 0016,
  and a reload that would pass them is refused.
- **Parameters keep their values by name**, clamped to the new range. One that still
  has the old module's default takes the new one, since editing a default is a common
  reason to reload. The next tick carries all of them (ADR 0007).
- **Sounds and actions are the new module's.** Held buttons are forgotten. The number
  of the tick goes on.

**A module that fails while running pauses the game.** A fault (ADR 0033) stops the
ticks; the window stays open with the last picture and the
error, and nothing is saved. The next module that loads continues from the last state
the engine took, which it does as the game starts and then every second of ticks. The
world keeps what the failed tick had written. A module that fails as the game starts
stops it from starting, as a linked game's error does, and leaves its save alone.

## Consequences

- Changing a rule, a texture or a new block shows in the running game with no
  loading.
- `Game::restore` now also runs during play, and more than once in a session, each
  time on a new game. Bytes a game cannot read keep the old module running.
- After a failure, up to a second of the game's own state is lost but not the blocks
  changed in that second, so the two can disagree slightly.
- Closing the window while paused loses what changed since the last save, at most its
  interval (ADR 0032); the panel says that nothing is being saved.
- A save holds every parameter's value, so a default edited while the game is closed
  does not reach an existing save, whose value then counts as chosen. Saving only the
  values that differ would fix that, but a new default of a terrain setting would then
  move the ground under what players built.
- Changing a block's declared name leaves the placed ones magenta.
- `Game::save` runs every second, so it should be cheap; the sandbox's is one small
  record.
- A linked game that panics ends the program, as before.

## Alternatives considered

- **Reopening the save in memory:** reuses M11 whole, but the terrain would load again
  at every reload.
- **Ids in the new order, chunks rewritten:** no names to pass, but every loaded chunk
  is rewritten, with the jobs and meshes under way.
- **Closing on a failure:** simpler, but each panic while developing costs a restart.
- **Undoing the failed tick's writes:** exact, but every tick would pay for a journal.
