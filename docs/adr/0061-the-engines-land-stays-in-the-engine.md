# 0061. The engine's land stays in the engine

Status: Accepted
Date: 2027-01-01

Completes 0055, which left this to M23b.

## Context

The roadmap asks whether the land (how biomes are placed and blended, the sea, the trees) leaves the
engine for a library that a game links into its module. It leaves only if all three hold: with 8
threads, filling the view takes at most some 10 % longer; every block comes out the same; and the
land in the engine stands in the way of something real, such as the rivers or mods.

## Decision

**It stays.** The third does not hold, so the other two are not measured.

- **Rivers** shape the ground and plan their course from outside (ADRs 0059, 0060). What they lack,
  water above the sea's level, is one more thing a stage may say.
- **Mods** add biomes and trees to one list because the engine joins the lists (ADR 0049). In a
  library inside one module, a second mod would have no way in.
- **A game that wants none of it** has `Land::Empty`.

What is known of the first: a prototype took 2.8 times as long with 8 threads, since copies worked
out the same columns again (ADR 0055). Maps could share them on native. In a browser each worker
makes its own, as it does with the engine's columns today.

## Consequences

- Rule 4 of ADR 0055 stands: what is new starts outside, as a stage.
- The output of the land stays covered by `GENERATOR_VERSION`.
- **What would open it again:** something a game or mod needs that no stage, map or setting can
  give, with the land in the engine as the reason.

## Alternatives considered

- **Measuring first, with the land written again as a module over maps:** the roadmap's way, but a
  large step of code whose number could not change the answer.
- **Moving it out for a smaller engine:** some 3000 lines less, but every game of biomes would carry
  them, and a mend to the land would need each game built again.
