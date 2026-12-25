# 0031. Edits belong to the terrain they were made on

Status: Accepted
Date: 2026-12-24

Amends 0025.

## Context

ADR 0025 discards every edit when the game asks for a different `WorldGenDef`.
That was harmless while edits lasted one session. With saves (M11), touching a
terrain slider would erase from storage what the player built.

## Decision

**Edits are kept per terrain.** The engine keeps, for each definition a world has
been edited under, the chunks edited there. Asking for another definition shows
that terrain with its own edits, none at first; asking for the first one again
brings its edits back. All of them are saved (ADR 0030). This replaces, in ADR
0025, "a different definition ... discards edits"; the rest of it stands, so 0025 is
amended and not superseded, as ADR 0020 did with 0008.

- **Same terrain** means the same seed and equal settings after clamping, with
  blocks compared by name. A save lists settings by name, so that a setting added
  later can say which value old terrains had. Those names are part of the format.
- **An edit goes to the terrain its chunk shows.** While a new definition loads,
  old chunks stay in view until replaced; one edited then keeps the edit in the old
  terrain.
- **Edited chunks that are not loaded are kept encoded** (ADR 0030), and the job
  that would generate one decodes it instead.
- The first `stream` still removes what the game wrote before it, and a world that
  never streams has one set of edits, all its chunks.

## Consequences

- No slider and no change of the game's defaults destroys a player's work.
- A game that changes its terrain settings in an update opens old saves without
  their edits in view, though still stored. It should save its settings with its
  state (ADR 0032) and keep asking for them.
- Edited chunks away from the centre take about 1.4 KB instead of 64 KiB.
- Edits of terrains nobody asks for again stay in the save. Removing them is for a
  tool, when one is needed.
- **Dimensions and portals:** a dimension's name joins the definition as part of
  what the edits belong to.

## Alternatives considered

- **Discarding, as today:** no new state, but a touch of a slider loses a world.
- **Keeping edits whatever the terrain:** nothing is lost, but cubes of the old
  terrain stand in the middle of the new one.
- **Fixing the definition when a save is created:** safest for a finished game,
  which can do it by itself, but the sandbox's sliders would stop working.
