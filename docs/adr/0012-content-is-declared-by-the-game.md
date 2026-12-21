# 0012. Content is declared by the game; the engine ships none

Status: Accepted
Date: 2026-12-21

## Context

M3 creates the block registry. ADR 0004 settles how content is named
(`namespace:name`, numeric ids assigned at run time, the name table in saves
and sent to clients), but not who defines it. Games and mods should add and
change blocks, and later entity kinds, items and the like, without touching
engine code; ADR 0003 puts game code in WebAssembly modules from M12 on, and
until then in Rust linked into the sandbox, under the same API rules. Games
already declare actions and parameters in `Game::init` through `Setup`
(ADRs 0005, 0007).

## Decision

The engine defines no content. Every kind of thing that can exist in the
world, blocks first and later entity kinds, is **declared by the game** in
`Game::init`, through `Setup`, as plain data (ADR 0003): a definition with a
name, which `Setup` turns into a handle (`BlockId`). The one exception is
`hive:air`, id 0, because a chunk needs an empty block; the `hive` namespace
of content names is reserved for it and for content the engine itself may
need later (action and parameter names, ADR 0007, are not content and are
not affected). Each kind of content has its own names: a block may share its
name with an action, a parameter or another kind of content. After `init`
the registry is frozen; ids follow the order of declaration, so they can
differ between two runs of a changed game: an id is never written to disk or
sent without the name table (ADR 0004).

A definition holds only **engine properties**: what an engine system reads
to draw, mesh, light or collide with the block. Each property arrives with
the milestone that first uses it (M3: name and debug color; M4: whether it
hides its neighbours' faces; M5: textures; M9: collision; phase 3: light and
PBR material). **Game rules** (hardness, tools, drops, sounds) are not engine
properties: the game keeps them in its own state, indexed by `BlockId`.
Behaviour (what a block does on a tick or when broken) is game code reacting
to events, not a callback held by the engine.

## Consequences

- A new block or a changed one is a change to the game's code, never the
  engine's; at M12 it reloads with the module.
- The engine has no opinion about game rules, so different games built on it
  can differ in them freely.
- The sandbox declares its own test blocks (`sandbox:stone`, ...) from M3 on;
  the roadmap's and ARCHITECTURE.md's `hive:stone` examples become
  `sandbox:stone`.
- Where the declared blocks are placed, the world, is settled by ADR 0013.
- Properties such as "liquid" mean nothing until a system implements them
  (flow, meshing, rendering): the definition grows with the systems.
- Module reload (M12) must decide what happens to a world that holds a block
  whose definition changed or disappeared; settled by M12's plan.
- Several modules, each with its own namespace (mods beside a game), need
  only the registry to accept declarations from more than one source;
  settled with modding beyond M12.
- Entity kinds follow the same rule; their definition is settled by the
  milestone that first stores entities.

## Alternatives considered

- **The engine ships a base set of blocks (`hive:stone`, `hive:water`):**
  less work for a first game, but every game inherits the engine's content
  and its rules.
- **Hardness, drops and the like as engine properties:** convenient for a
  Minecraft-like game, but they are game rules, and the engine would grow a
  field for every game's needs.
- **Definitions in data files (TOML, JSON) read by the engine:** no code for
  a simple block; can be added later as one more source of the same plain
  definitions, without changing this decision.
