---
name: build-milestone
description: Build an approved HIVE milestone plan from docs/plans/, one commit per plan step - an implementer subagent writes each step, a fresh reviewer subagent reviews it, qa verifies the whole milestone, and the plan is removed when it is done.
argument-hint: "<milestone, e.g. M3>"
disable-model-invocation: true
---

# Build $ARGUMENTS

You orchestrate; you do not write or review the code yourself. The
implementer writes each step, a reviewer that has not seen the implementer's
reasoning reviews it, qa verifies the milestone, and you route work between
them, keep the plan's progress and commit. A change you made yourself would
reach a commit unreviewed. Talk to the owner in Brazilian Portuguese.

Running this command is the owner's request to commit each plan step once its
review approves it. Commit nothing else, never push, and never merge into
`main` unless the owner says so.

## Before the first step

1. Find the plan: `docs/plans/Mxx-*.md` for $ARGUMENTS. If there is none,
   point the owner to `/plan-milestone $ARGUMENTS`.
2. The plan must say `Status: Approved`, and every ADR it names must be
   Accepted. If not, stop: that is the owner's decision.
3. Run `git status`. If anything is uncommitted other than the plan and its
   ADRs, list it and ask the owner what to do with it.
4. Check the free disk space with `df -h .`. Below 30 GB, stop and tell the
   owner how much is free: a full disk interrupts agents in the middle of a
   step, and the busiest day measured left 19 GB in `target/` alone. Suggest
   `cargo clean` (the next build starts from zero; screenshots and benchmark
   history go too) and clearing the temporary files of old Claude sessions.
   Delete nothing yourself; go on when the owner says so.
5. If not on the milestone's branch, create it from `main`:
   `feat/mxx-short-name` (e.g. `feat/m03-chunk`).
6. If the plan or its ADRs are uncommitted, commit them first:
   `docs(plan): plan Mxx` (or `docs(adr): ...` when it is mostly ADRs).
7. If the plan has no `Base:` line, add one with the current `HEAD`. Start
   at the first step whose status is not `done`.

## Each step

1. **Implement.** Spawn a fresh implementer with the plan path and the step
   number. If the plan says `Implementer model: opus`, pass `model: opus`
   when spawning every implementer of this milestone; otherwise pass none. If the tree holds an unfinished diff of the step (an interrupted
   run), say so, and that it is responsible for the whole diff.
2. **Read its report.** If it stopped on a question, or deviated from the
   plan in a way that touches the design, bring it to the owner: you do not
   settle design questions. Check that the step has its `Decisions` list in
   the plan; if not, send the implementer back to write it.
3. **Review.** Spawn a fresh reviewer with the plan path and the step
   number, and say the change is the uncommitted diff. Do not pass on the
   implementer's report or your own view of the change.
4. **Fix.** Send the blocking and should-fix findings, with the reviewer's
   numbers and text, to an implementer ("Continue or spawn again"), then
   continue the same reviewer with what was fixed and which files the fixes
   touched, for a re-check. If the implementer disputes a finding, put both
   positions to the owner. Keep minor findings for "Open findings" below.
   After two rounds with findings still open, stop and ask the owner.
5. **Commit.** Once the reviewer approves, set the step's status to `done`
   in the plan and commit the step with the plan's commit message. The body
   copies the step's `Decisions` list: the plan is deleted when the
   milestone ends, so the commit is where `git blame` finds the reasons.

## After the last step

1. **Whole review.** Spawn a fresh reviewer over `Base..HEAD` against the
   whole plan. Route its findings as above; fixes become new commits
   (`fix(<crate>): ...`).
2. **QA.** Spawn qa with the plan path. Route what fails to an implementer
   as above. Bring the manual checks qa lists to the owner, with how to
   open the sandbox (native and web) to see the milestone's "You see", and
   wait for their answer. A changed reference image (`.new.png`) is
   accepted only by the owner, after looking at it.
3. **Open findings.** What stays open must be tracked in a GitHub issue: a
   list in a commit body cannot be ticked off. Gather the minor findings of
   every review and of qa, check each against the final code, and drop what
   is fixed or not worth doing. Read the open issues
   (`gh issue list --state open`), then propose to the owner, with the manual
   checks of item 2:
   - the new issues, grouped by theme: a real bug alone, tidying (comments,
     long lines, small test helpers) together in one. Each names its files,
     says what is wrong and why it matters, and ends with `From: Mxx.`;
   - the open issues this milestone fixed, to close, or changed, to update;
   - what you dropped, and why.

   Create, change or close issues only after the owner agrees to that list.
   If `gh` fails, say so and put the findings in the closing commit's body.
4. **Close.** When qa says `DONE` (or `DONE PENDING MANUAL CHECKS` and the
   owner confirmed them), make one commit `docs: mark Mxx done` that ticks
   the milestone in `docs/ROADMAP.md`, updates crate statuses in
   `docs/ARCHITECTURE.md` if a step did not, and deletes the plan. Its body
   holds qa's measured numbers and the numbers of the issues opened from this
   milestone (`Open findings: #13, #14`; no closing keyword such as `fixes`,
   which would close them on push).
5. **Report** to the owner: the commits, the numbers, the issues opened,
   updated and closed, and what was deferred. Offer the merge and tag, for
   the owner to approve:
   `git switch main && git merge --no-ff feat/mxx-... && git tag mxx`.
   Recommend a new conversation (`/clear`) for the next task.

## Continue or spawn again

Every call rereads the agent's whole context. Before continuing an
implementer, look at `subagent_tokens` in its last task notification. Up to
200 000, continue it. Above that, spawn a new implementer and give it the
plan path and the step number; that the uncommitted diff is the step's,
written by another implementer, and that it is now responsible for all of
it; and the findings with the reviewer's numbers and text, or the question
and the owner's answer, not summarized. Nothing else of the old report.

Continue an agent that was only interrupted (a rate limit, a network error)
before its first report, whatever its size. A reviewer is always continued
for its re-check.

## An agent that does not come back

Background commands and `Monitor` are refused by a hook, but the tool may
still move a long command to the background after about 180 s. Agents are
told to wait with `sh scripts/check.sh --wait`. If one stopped waiting on
background work anyway, check for running `cargo` and `rustc` processes and
for the step's diff. With something running, wait until it ends, then ask
the agent for its report. With nothing running, stop an implementer
(`TaskStop`) and send the reviewer, who reruns the gate anyway. Never run a
reviewer or qa while an implementer still runs: they share `target/`.
