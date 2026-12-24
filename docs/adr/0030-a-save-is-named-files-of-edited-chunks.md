# 0030. A save is a set of small files holding the edited chunks

Status: Accepted
Date: 2026-12-24

Amends 0012.

## Context

M11 writes worlds to disk. ADR 0004 asks for explicit, little-endian, versioned
data that travels with the block names, ADR 0024 for `i64` coordinates, ADR 0025
for loading by chunk, and ADR 0019 leaves to M11 how a save names its generator.
Terrain comes back from its seed, so only edited chunks need storing. Browsers
have no files; IndexedDB stores named values, asynchronously.

In a prototype (sandbox terrain, development machine) an edited chunk, as a
palette and runs of equal blocks, takes 1.4 KB on average against 64 KiB in
memory, 52 KB at worst (random blocks), about 20 µs to encode and 32 µs to
decode. Ten thousand edited chunks are then 14 to 18 MB.

## Decision

**A save is a set of named files**, the same bytes on every platform: `world.hive`
(parameters and the game's state) and one file per *region* of 16³ chunks that has
edits, for each terrain (ADR 0031). `hive-persistence` (layer 2) turns a world's edits
into these files and back, and does no input or output, so `hive` uses it in every
build, the headless one included. `hive-platform` stores the files.

- **An edited chunk is stored whole**, not as a list of changes.
- **Everything is read when the save opens** and stays in memory encoded. Playing
  never waits for storage. Saving writes only the files that changed.
- **Every file stands alone:** it has its own format version, the names of the
  blocks it uses, the terrain it belongs to, and a checksum per record. Any subset of
  a save's files opens, so an interrupted save never makes one unreadable. A block is an index into those names,
  never a run-time id.
- **Compatibility.** Every released version of the format stays readable, checked
  by a save of each version committed as a test. A file that is newer or damaged
  stops the save from opening, with the file's name, and nothing is written.
- **A block the game no longer declares** becomes a solid magenta block with its
  old name, and is saved under that name, so declaring it again brings it back.
  The engine adds these after the game's own when a save opens. This amends ADR
  0012, whose registry froze right after `init`: it now freezes once they are added,
  still before the first tick, and the ids of the game's blocks do not change.
- **The generator has a version**, `hive_worldgen::GENERATOR_VERSION`, raised
  whenever an existing definition gives other blocks. A save made with another
  version opens: edited chunks are as they were, the rest is the new terrain, and
  the engine warns that there may be seams.

## Consequences

- An autosave after a few edits writes a few kilobytes.
- Edits are limited by memory, at about 1.4 KB a chunk. Reading regions on demand
  can come later without changing the format.
- Files are replaced one by one, `world.hive` last: a crash between two replacements
  can leave some regions one save newer than others and than the player.
- A chunk with one edit no longer follows a new generator.
- Old readers are kept for good: format changes should be few.
- **Dimensions** (ROADMAP) add a name to a region's terrain, in a later version
  that reads version 1 as a single dimension.

## Alternatives considered

- **One file:** simplest to copy, but every autosave rewrites the whole world.
- **Regions read on demand:** no limit from memory, but every chunk would wait for
  storage to learn whether it has edits.
- **Only the changed blocks:** smaller for a few edits, but they would land at
  random in terrain that a new generator moved.
- **A database (SQLite, redb):** solves atomic writes, but adds a large dependency
  and does not run on the web as it does on native.
- **serde with a binary format:** less code, but the layout would follow our
  structs, against ADR 0004.
- **A compression crate:** smaller files, not needed at 1.4 KB a chunk.
- **Refusing a save with another generator, or keeping old generators:** the first
  loses every world at each improvement, the second keeps their code forever.
