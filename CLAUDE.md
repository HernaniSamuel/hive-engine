# HIVE — Highly Impressive Voxel Engine

Rust voxel engine for native and web games. Map: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).
Plan: [docs/ROADMAP.md](docs/ROADMAP.md). Decisions: [docs/adr/](docs/adr/).

## Language

Everything in the repository is in English: code, comments, docs, plans, ADRs,
commit messages. Talk to the project owner in Brazilian Portuguese.

## Workflow

Work happens one milestone at a time, in four roles. Each role is a subagent in
[.claude/agents/](.claude/agents/) with its own context window. When the owner
asks for one of these steps, delegate to that agent instead of doing the work in
the main session.

1. **planner** writes `docs/plans/Mxx-name.md` (Status: Draft). No code.
2. **The owner** reviews the plan and sets `Status: Approved`.
3. **implementer** builds exactly the approved plan, keeping the gate green.
4. **reviewer** reads the change against the plan. Reports; does not fix.
5. **qa** runs the gate, measures, checks every "Done when" item.
6. **The owner** commits, ticks the roadmap, and deletes the plan.

Findings from 4 or 5 go back to the implementer; repeat until both pass.

## Quality gate

All must pass before a milestone is done:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy --workspace --target wasm32-unknown-unknown -- -D warnings
cargo test --workspace
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
```

Plus any benchmark or manual check the plan names (browser run, visual check).

## Rules the lints cannot check

- **Crate docs.** Every `lib.rs` opens with `//!` docs: what the crate does,
  what it deliberately does not do, its main entry points, its invariants, and
  which contract from ARCHITECTURE.md it implements. Every module opens with a
  short `//!`. Someone reading one file must not need tacit knowledge.
- **Comments say why**, not what. Non-obvious numbers (sizes, thresholds,
  magic constants) name where they come from or how they were measured.
- **Public items** document `# Panics`, `# Errors` and `# Safety` when they apply.
- **Dependencies** go in `[workspace.dependencies]`, and only when a plan lists them.
- **Every crate** has `[lints] workspace = true` and `version/edition.workspace = true`.
- **Layering:** follow the dependency rule in ARCHITECTURE.md. Breaking it needs an ADR.
- **Performance claims** come with numbers: a benchmark or a metric from
  `hive-diagnostics`, before and after. Put them in the commit message.
- **ARCHITECTURE.md** changes in the same commit as the code it describes.

## Commits

One milestone per branch (`m03-chunk`), merged into `main`. Commit messages
start with the milestone: `M3: add chunk storage and coordinate types`.
