# 0057. A stage is part of the terrain, by its name, version and values

Status: Accepted
Date: 2026-12-31

Amends 0031, 0036 and 0049.

## Context

Edits belong to the terrain they were made on, which a save names by its settings (ADR 0031).
What a game's stage does is code, which has no settings to compare, and `GENERATOR_VERSION`
covers only the engine's stages. While a game is developed its module is swapped many times an
hour (ADR 0036), mostly for changes that touch no stage.

## Decision

**`Setup::stage(StageDef)`, in `init`**, declares a stage: a name `namespace:name`, a `version`
and the names of its values. At most 32 stages of at most 16 values each.

**The tick asks for them:** `WorldGenDef` gains `stages`, each with its values, all finite, and
its place: before the engine's trees or after them. They run in the order listed. One that is
not listed does not exist for that world.

**The terrain of a world includes each listed stage**: its name, version, place, order and values,
by name. **The author raises the version when the stage's output changes**, and the world is
then another terrain, with edits of its own, as when a biome changes. Without stages the
definition and its record are those of before M23a.

**A reload with stages in use makes the unedited chunks again**, in the background, with the new
code. If the version is the same, the terrain and its edits stay: an edited chunk is kept whole, as
it is. The reload itself does this, before the new module's first tick, and what the old module was
still making is made again. A chunk that comes out equal is not a change, so a reload that touched
no stage shows nothing.

## Consequences

- An island's shape can be tuned with the game open and a house standing on it.
- An author who forgets the version leaves seams between edited chunks and new land. The engine
  cannot tell: it does not know a module that changed a sound from one that changed a stage.
- A slider at 0 can leave the stage out, which brings back the world without it.
- The blocks a stage writes are not in the record, since only its code knows them.
- Orders (ADR 0045) still owed to chunks of a terrain with a stage that the new module does not
  have, or has with another version or other values, are carried out with the old module, which
  stays in memory until then.
- An update of a game that raises a version hides what players built, as ADR 0049 says of
  biomes; the same later answer serves both, but old code must then still be at hand.

## Alternatives considered

- **A hash of the module as the version:** never a seam, but each build of the game would hide
  every building.
- **No version:** nothing goes out of view, but an update can bury a building with no sign of it.
- **Edits of an older version reported, not hidden**, as with `GENERATOR_VERSION`: that is for a
  change the engine should never make; a game changes its land on purpose.
- **Stages always on once declared:** no list in the tick, but no slider to leave one out, and a
  mod would have no say.
