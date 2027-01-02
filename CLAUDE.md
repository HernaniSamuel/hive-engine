# HIVE — Highly Impressive Voxel Engine

Rust voxel engine for native and web games. Map: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).
Plan: [docs/ROADMAP.md](docs/ROADMAP.md). Decisions: [docs/adr/](docs/adr/).

## Language

Everything in the repository is in English: code, comments, docs, plans, ADRs,
commit messages. Talk to the project owner in Brazilian Portuguese.

## Workflow

One milestone at a time, started by the owner:

1. **`/plan-milestone Mxx`** — the main session settles the open questions
   with the owner, writes the plan in `docs/plans/` and any Proposed ADRs,
   and a fresh **plan-reviewer** reviews them.
2. **The owner** sets the plan to `Approved` and the ADRs to `Accepted`.
3. **`/build-milestone Mxx`**, in a new conversation — per plan step, a fresh
   **implementer** writes it, a fresh **reviewer** reviews it, and it is
   committed; then a whole review, **qa** verifies "Done when", and the
   plan is deleted in a `docs: mark Mxx done` commit.
4. **The owner** merges the branch into `main` and tags it.

The agents live in [.claude/agents/](.claude/agents/), the two commands in
[.claude/skills/](.claude/skills/). The main session runs on Opus; the agents
run on Sonnet, except implementers of a plan that says
`Implementer model: opus`. Outside a milestone (a quick fix, a
question), work directly, still within these rules.

When you make a design decision no ADR covers, write a Proposed ADR and flag
it to the owner. Record smaller choices under the step's `Decisions` in the
plan, or in the commit body when there is no plan.

## Quality gate

```sh
sh scripts/check.sh           # everything, as a human reads it
sh scripts/check.sh --quiet   # for agents: one line per gate, failures only
```

It runs `cargo fmt --check`, clippy for native and for `wasm32-unknown-unknown`
with `-D warnings`, the `headless` gate (`hive` without its `client` feature
builds and pulls in neither winit nor wgpu: ADR 0004), the tests, the
`worldgen-wasm` gate (`hive-noise`'s grids of values and `hive-worldgen`'s
determinism cases, built for `wasm32-unknown-unknown` in release, give the same
hashes as on native: ADRs 0019 and 0058), the `mesh-wasm` gate (`hive-mesh`'s
meshers, run from bytes in Node in a module whose every import throws, give the
meshes they give in place: ADR 0043), and rustdoc with `-D warnings`. From M1
on the tests need a GPU or a software adapter (WARP on Windows, lavapipe on
Linux); on a machine with neither, `cargo test` fails by design. `cargo test`,
`worldgen-wasm` and `mesh-wasm` need Node, 18 or later, on `PATH`. Run commands
in the foreground: a hook refuses background commands and `Monitor`, and another
holds the implementer until the gate passes (`.claude/settings.json`).

## Seeing the result

Every milestone ends with something visible (the plan's "You see"). The
tools below arrive with the milestones named; until then, the rule that
uses them does not apply.

- **Screenshots (M1).** The sandbox renders a named scene, saves a PNG and
  exits: `cargo run -p sandbox -- --screenshot <scene>` (no window,
  desktop only) writes `target/screenshots/<scene>.png` and prints the path.
  Scenes: `chunk` (the chunk of textured test shapes from the start view,
  borders on, no panel), `panel` (the same with the debug panel, at 1280×1360,
  tall enough for both of the panel's columns), `wireframe` (the same
  with the edges of every visible triangle drawn over the faces), `xray` (the
  naive mesh with the edges of the hidden faces too), `terrain` (the generated
  hills from their start view, borders off), `streaming` (that view with the
  terrain partly loaded, under the panel and the two views of the map of the
  chunks), `editing` (the shapes from close by,
  with blocks broken and placed and the targeted one outlined), `mountains`
  (the terrain with amplitude 400 and wavelength 1024, borders off),
  `collision` (the shapes with the collision boxes on and borders off: a body on
  the stairs, pushed against the next step), `narrow` (the scene `panel` at
  800×960, where the panel's columns are the tabs of one; its narrower view
  leaves only a corner of the cube of the chosen block), `saving` (the scene
  `panel` with the panel's group `save` and a failed save), `reload` (the
  scene `panel` with the panel's group `game` and a failed build of the game's
  module), `blast` (the view of `terrain` after a crater and a
  ball of brick were ordered before the terrain had loaded), `rooms` (the brick room of the world of two rooms
  from inside, with the panel, at the size of `panel`, borders off), `sky`
  (the terrain under the window's sky, turned to its black hole, borders off;
  the other scenes have a flat background), `biomes` (the world of biomes
  from its start view, where the sea, a beach, plains, desert and pines on
  a mountain meet, borders off), `biome-map` (the same with the panel, at the
  size of `panel`, the map of the chunks folded and that of the biomes under
  it), `forest` (among the trees of the world of biomes at eye height, borders
  on, no panel), `coast` (that world from a little above a beach, the sea on
  one side and land on the other, borders off), `islands` (that world from a
  little below the tops of two floating islands, which a stage of the game
  makes, the land under them, borders off) and `village` (that world from a
  little above a village, which another stage makes, a road leaving it, borders
  off). Every scene has the crosshair and the cube of the chosen block.
  `--hosted` after the scene plays the game as a WebAssembly module and writes
  `target/screenshots/<scene>-hosted.png`. `--set <name=value,...>`, in any
  place, sets values first (README) and writes `<scene>-changed.png`
  (`<scene>-hosted-changed.png`), and so does `--view <x,y,z,yaw,pitch>`, which
  starts the camera there (not in `editing`). The `values` and `view` lines of
  the text the owner copies with the panel's `copy state` go behind the two.
  Agents use it whenever a step changes what is drawn, and open the image
  to look at it; they check `terrain`, `editing`, `coast`, `islands` and
  `village` with `--hosted` too.
  Screenshots go to `target/screenshots/`: never committed.
- **The page (M16).** `node scripts/web-benchmark.mjs benchmark` (README)
  runs the built web page in an installed Chromium browser without a window
  and prints its report; `--picture <file>` saves a picture of the page. It
  needs `trunk -C examples/sandbox build --release` first, a GPU and Node 22.
  No gate runs it.
- **Shader validation (M2).** `cargo test` parses and validates every WGSL
  file with naga, so a shader error fails the gate, not the window.
- **Reference images (M2).** A scene is rendered and compared, within a
  tolerance, with an approved image in `tests/golden/`. Small resolution
  (about 320×180), one image per visual feature, never one per milestone.
  A test whose picture changed writes `<name>.new.png` beside the old one
  and fails; **only the owner** accepts it, by looking at it and moving it
  over the old one. Agents never do. Reference images are plain PNGs, not
  Git LFS, and at most 50 KB each (ADR 0011).

## Rules the lints cannot check

- **Crate docs.** Every `lib.rs` opens with `//!` docs: what the crate does,
  what it deliberately does not do, its main entry points, its invariants, and
  which contract from ARCHITECTURE.md it implements. Every module opens with a
  short `//!`. Someone reading one file must not need tacit knowledge.
- **Comments say why**, not what. Non-obvious numbers (sizes, thresholds,
  magic constants) name where they come from or how they were measured.
- **Public items** document `# Panics`, `# Errors` and `# Safety` when they apply.
- **Dependencies** go in `[workspace.dependencies]`, only when a plan lists
  them, with the reason in the commit body.
- **Every crate** has `[lints] workspace = true` and `version/edition.workspace = true`.
- **Layering:** follow the dependency rule in ARCHITECTURE.md. Breaking it needs an ADR.
- **Performance claims** come with numbers, before and after, from a
  benchmark or a `hive-diagnostics` metric, in the commit body.
- **ARCHITECTURE.md** is a map of about 3 000 words, and changes in the same
  commit as the code it describes. It changes only for a crate, a layer, a
  contract, a rule that holds across crates or an entry point. How a module
  works, with its numbers and special cases, goes in that module's docs and is
  not repeated there.
- **Reading:** for Rust symbols prefer the `LSP` tool over text search; read
  ranges of large files, not whole files; do not reread what has not changed.

## Git

- **`main` is always green.** Every commit builds and passes the gate, so
  `git bisect run` can find any regression, including a performance one.
- **Commits:** [Conventional Commits](https://www.conventionalcommits.org/),
  one logical change each:
  `<type>(<scope>): <imperative summary, lowercase, no period>`.
  Types: `feat`, `fix`, `perf`, `refactor`, `test`, `docs`, `build`, `ci`,
  `chore`. Scope: the crate without `hive-` (`world`, `mesh`, `render`, ...),
  or `adr`, `plan`, `roadmap`. Example: `perf(mesh): binary greedy meshing`.
- **Branches:** `feat/mxx-short-name` per milestone, merged into `main` with
  `--no-ff`, then tagged `mxx`. Only commit when asked or inside
  `/build-milestone`; never push or merge without the owner's word.
- **Variants:**
  - *Algorithm variants* (two meshers, two light propagators) live side by
    side in the code, behind the same trait, measured by the same benchmark.
    Not in branches.
  - *Experiments* (a whole technique that may be thrown away) go on
    `exp/short-name`, in a separate worktree
    (`git worktree add ../hive-exp-name -b exp/short-name`) so both versions
    build and run side by side. An abandoned one is tagged
    `archive/short-name` before its branch is deleted, and its result, with
    numbers, goes into an ADR's "Alternatives considered".
- **Binary assets** (textures, sounds, models; not reference images, ADR 0011)
  of at most 64 KB are plain files; a larger one goes to Git LFS (ADR 0017).
  They live in the `assets/` directory of the crate that uses them, and
  `cargo test` fails on an oversized one.
