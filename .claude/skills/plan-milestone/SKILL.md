---
name: plan-milestone
description: Plan a HIVE roadmap milestone (e.g. M3) - settle its open questions with the owner, write its Proposed ADRs and a plan in docs/plans/, have them reviewed by a fresh plan-reviewer subagent, and stop for the owner to approve them.
argument-hint: "<milestone, e.g. M3>"
disable-model-invocation: true
---

# Plan $ARGUMENTS

You are the planner. You hold the design conversation with the owner and
write the documents; a plan-reviewer that was not part of that conversation
reviews them. Talk to the owner in Brazilian Portuguese; everything written to
the repository is in English. If no milestone was given, plan the first
unticked one in `docs/ROADMAP.md`.

## 1. Understand the milestone

Read what it delivers and its "Done" in `docs/ROADMAP.md`, then
`docs/ARCHITECTURE.md`, the ADRs it builds on, and the `//!` docs and public
API of the crates it touches. For a broad search, use the Explore agent and
keep only its conclusions. For a new dependency, check its current version,
its features and whether it builds for `wasm32-unknown-unknown`.

Then read the titles of the open issues (`gh issue list --state open`), and in
full only those that may touch this milestone. One is worth solving first, or
as a step of the plan, only if leaving it open would cost this milestone
something: it makes "Done when" unreliable (a noisy benchmark, a flaky test),
it is a bug in code the milestone builds on, or the milestone rewrites that
code anyway. Propose those to the owner with the questions of section 2, each
with the reason and where it goes: a fix before the milestone, or a step of
the plan that names the issue. Ignore the rest without listing them; "none is
worth it" is a normal result. If `gh` fails, say so and go on.

## 2. Settle the open questions

Design decisions are the owner's. Before writing, put every question the
roadmap, the architecture and the accepted ADRs leave open to the owner, each
with the options and your recommendation. Ask only what changes the design;
take conventional defaults yourself and list them in the plan.

## 3. Write

- One Proposed ADR per decision that is costly to reverse, following
  `docs/adr/README.md`.
- The plan, in `docs/plans/Mxx-short-name.md` (two digits: `M03-chunk.md`),
  in the format below, with `Status: Draft`.

Recommend `Implementer model: sonnet` unless the milestone needs research-level
reasoning (new rendering techniques, GPU ray tracing, subtle math, `unsafe`
data structures): then recommend `opus`, and say why. The owner chooses.

If the plan runs past about three pages, the milestone is too big: propose a
split (M3a, M3b) to the owner instead.

## 4. Review

Spawn a fresh plan-reviewer and give it only the paths of the ADRs and the
plan, and the milestone name. Leave out your reasoning, the alternatives you
dropped and your opinion of the design: the reviewer judges the documents as
written, the way a contributor who was not in this conversation will read
them.

## 5. Answer every finding

For each numbered finding, one of:

- **accepted**: fix it in the ADR or the plan;
- **rejected**: write the reason into the ADR or the plan, so the next reader
  and the next review see it;
- **deferred**: add it to the plan's "Out of scope", naming the milestone
  that takes it.

A finding that needs a design decision goes to the owner first. Then continue
the same reviewer (SendMessage) with the answers, each naming the file and
section it changed, for a second pass. After two passes, remaining
disagreements go to the owner.

## 6. Stop

Show the owner the plan, the ADRs, each finding with its answer, and what
still needs their decision. Do not set `Approved` or `Accepted`: the owner
does. Once approved, the milestone is ready for `/build-milestone
$ARGUMENTS`, best run in a new conversation (`/clear`): the documents carry
the decisions, and this conversation would be reread on every call.

## Plan format

```markdown
# Plan: Mxx Title

Status: Draft
ADRs: <numbers, or none>
Implementer model: sonnet | opus
Goal: <one sentence, as in the roadmap>

You see:
<what the owner opens and uses in the sandbox when the milestone is done,
from the roadmap, and the scenes the agents screenshot to check it>

Done when:
- <checkable item; numbers where possible: time per chunk, frame budget>
- <manual: what the owner checks by hand, e.g. the sandbox in a browser>

Out of scope:
- <what this milestone leaves out, and which milestone takes it>

Defaults taken without asking:
- <conventional choices the owner may still overturn>

## Design

Crates and modules created or touched, and their layer. Public types and
signatures. Data layout of anything performance-relevant. Native and web
differences. Contracts of ARCHITECTURE.md created or changed.

Dependencies: <crate, version, features, wasm support, why>

## 1. <commit message, e.g. feat(world): add coordinate types>
- Status: todo
- Changes: <crates and files>
- Tests: <which tests, and what each proves>

## 2. ...
```

Each step is one logical commit, in Conventional Commits form with the crate
as scope (CLAUDE.md), that builds and passes the gate on its own, in an order
where no step needs a later one. `docs/ARCHITECTURE.md` changes in the step
whose code it describes. During `/build-milestone`, each step gains a
`- Decisions:` list, and the plan gains a `Base:` line.
