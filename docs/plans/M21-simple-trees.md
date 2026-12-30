# Plan: M21 Simple trees

Status: Approved
ADRs: 0051, 0052 (builds on 0012, 0019, 0031, 0033, 0043, 0049, 0050)
Implementer model: sonnet
Base: 5d3f3f3
Goal: a game declares trees as data, and the engine grows them whole across the borders of
chunks, the same whatever the order the chunks are made in.

You see:
`cargo run -p sandbox -- --world biomes`, or `?world=biomes` on the page, opens the world of
M20 with a fifth biome, a forest of oaks and some pines close to the start. A few oaks stand
in the plains, pines in the tundra and on the mountains below the snow, cacti in the desert.
Walk through the forest with the chunk borders on: every tree is whole. The slider
`sandbox:trees` thins or thickens them all, down to none. Agents screenshot the new scene
`forest` (among the trees at eye height, borders on, no panel), `biomes` and `biome-map`,
also with `--hosted`.

Done when:
- Chunks made in the streaming order, in reverse, from several threads, and each by a new
  generator are equal, in a view that holds every kind of tree (test, step 2).
- Every committed hash of a chunk is unchanged and `GENERATOR_VERSION` is still 1; new cases
  with trees give the same hashes on native and in `worldgen-wasm`.
- `load/trees` (step 2: the 9171 chunks of `load`, with the biomes and trees of the tables
  below) takes at most 1.25 times the same land without trees, `load/trees-none`. Prototype:
  174 → 193 ms. `load/hills` and `load/biomes` stay within 5 % of `Base` (72 and 160 ms).
- `cargo run --release -p sandbox -- --benchmark --world biomes` on the development machine:
  99th percentile of a frame's work at most 1.0 ms and `loaded` at most 1.5 s. On `Base` it
  has 0.65 ms and 1.19 s, 1.9 MiB of meshes and 0.074 ms of `gpu.scene`; the last two are
  reported with no target (the prototype has 1.9 times the faces of the whole view).
- `node scripts/web-benchmark.mjs benchmark` (hills, three runs each, medians) is no worse
  than on `Base` beyond the spread of the runs; with `world=biomes`, before and after are
  reported with no target.
- The scenes `terrain` and `mountains` are pixel by pixel those of `Base`. The reference
  images pass unchanged. The committed save opens with its edits.
- `scripts/check.sh` passes.
- Manual: the owner walks through the forest with the borders on, on desktop and in a
  browser, moves the slider, cuts a tree on a border, restarts and finds it cut.

Out of scope:
- See-through leaves; block shapes: their roadmap items. Leaves that fall when the trunk is
  cut: a game's rule, later.
- Trees drawn block by block: "Building templates". Small plants, ores, caves: their item.
- Trees that avoid water and rivers: M22. They already avoid a beach by its block.
- What distant terrain shows of trees: level of detail (ADR 0051 says from what).
- Trees on the biome map; trees in `Land::Hills`; recordings of their own for wood and leaves.
- Stages of mods that use this rule: "Mods and entities". The code is not made general for
  them now; ADR 0051 is what they share.

Defaults taken without asking:
- What the owner built in M20's world `biomes` goes out of view (chosen by the owner). A
  player saved there may stand inside the new ground or a tree: `player::walk` lifts the body
  out, as it does today.
- Leaves are solid. With another seed the player may land on top of a tree; with the default
  one the start is clear.
- No key chooses the new blocks; the middle button copies them. Leaves and needles sound and
  echo as grass, wood and cactus as dirt.
- The biomes and trees of `load/trees` keep the tables' values whatever the tuning.
- No reference image: `hive-render` draws nothing new.

## Design

**`hive-worldgen`** (layer 2), new module `trees.rs`.

```rust
pub enum Land { Hills(TerrainDef), Biomes { layout: BiomeLayout, biomes: Biomes, trees: Trees } }
pub struct BiomeLayout { pub size: f32, pub blend: f32, pub trees: f32 } // factor, 0..=4
pub struct Trees(Arc<[Tree]>); // new(Vec<Tree>, &Biomes); may be empty
pub struct Tree {
    pub name: String,
    pub trunk: BlockId, pub height: [u8; 2], // lowest, highest: 1..=64
    pub crown: Option<Crown>,
    pub spacing: u8,                         // blocks to any other trunk, 1..=32
    pub on: Vec<BlockId>,                    // surfaces it stands on, at most 16; empty: any
    pub grows: Vec<(String, f32)>,           // biome, density 0..=64; at most 64 biomes
}
pub struct Crown { pub leaves: BlockId, pub shape: CrownShape }
pub enum CrownShape { Ball { radius: u8 }, Cone { radius: u8, height: u8 } } // 1..=16, 1..=64
```

`Trees::new` clamps (a highest below the lowest becomes the lowest), sorts trees and their
biomes by name and `on` by id, removes repeats of `on`, sums the densities a tree gives one
biome and clamps the sum, then leaves out biomes that are not in `Biomes`, densities of 0 and
trees left with no biome. It panics on a repeated name and past the limits: its caller has
checked. `WorldGenDef::clamped` empties the list when `layout.trees` is 0, and sets
`layout.trees` to 0 when the list is empty, so that all lands without trees are one.

The stage `hive:trees`, of seed `S`, runs after `hive:biomes`, only when there are trees:

- **Candidates.** For a tree of seed `T = stage_seed(S, name)`, the world is cut in cells of
  4×4 columns, 64 to a chunk's ground. Cell `(i, j)`, its numbers taken as `u64` with
  `cast_unsigned` as in `seed.rs`, gives `a = mix(mix(T ^ i) ^ j)`, whose top
  53 bits are the draw, in 0..1, and `b = mix(a)`: bits 0–1 and 2–3 are the column's x and z in
  the cell, `b >> 8` modulo the number of heights gives the height, and `mix(b)` is the
  strength, lowest first; ties go by x, z and then name. It is a candidate if the draw is
  below `density * layout.trees / 64`, all in `f64`, for the biome of its column, and the
  surface block there is in `on` and is not air. The draw is compared with the tree's highest
  density first. The columns that pass take their ground from the kept heights if they are
  there; if not, `ground` works out each and keeps nothing: a chunk column at the edge of the
  search must not push out heights that the view needs.
- **Giving way.** A candidate is a tree unless a stronger one, of any kind, is nearer than the
  larger of the two `spacing`s (horizontal distance). The candidates of the 3×3 chunk columns
  are put in a grid of the same 4×4 cells, and each looks through the cells around it, nearest
  first, as far as the largest `spacing` of all, stopping at the first that beats it: many
  dense kinds make the search short. Never every pair.
- **Writing**, only over air above the height of the column written. The trunk goes from the
  block above the surface up `height` blocks. A ball is centred on the trunk's top block:
  `dx² + dy² + dz² <= r² + r/2`. A cone has layers `k` in `0..=height`, from one block above
  the trunk down: `w = r*k/height`, less 1 where `k` is even and `w > 1`, and `dx² + dz² <=
  w² + w/2`. All are integers, divisions rounded down. In each chunk all trunks are written
  first, then all crowns, each from the strongest tree down.
- **Reach** is at most 16 columns, and `spacing` 32, so a chunk needs the trees of 3×3 chunk
  columns, and each of those the candidates of 3×3. Columns past the edge of the world have
  none. A chunk wholly above the highest ground there can be plus the tallest tree looks at
  nothing, nor does one whose top is not above the lowest ground there can be or, asked only
  after that, since it needs the heights, the lowest of its own columns. A crown can hang
  below its own trunk's base over a slope, so what a tree covers in y counts its crown.

`columns.rs` becomes a store of any value by chunk column, used three times: the heights as
today (1024), and the candidates and the trees of a column (each at most 2048 columns, since
view distance 16 needs some 1400, and at most 262 144 entries of some 48 bytes, 13 MB; the
oldest leave first, the newest always stays). With the sandbox's trees both take under 2 MB.
With 30 kinds of density 40 in the forest the prototype has 91 000 candidates in the view of 12
chunks, and places its trees in 49 ms, heights kept. `forget_columns` empties all three.
The noise of the biomes is built once and shared by the tree stage and `Generator::ground`;
the choice of a column's surface block becomes one function, used by both stages.

**`hive-api`** (layer 5's contract; ABI 3), new `tree.rs`: `TreeDef`, `Crown`, `CrownShape` as
above with the API's `BlockId`, and `Growth { biome: String, density: f32 }`;
`BiomeLayout::trees`. `Setup::tree(TreeDef) -> Result<(), SetupError>` checks the name as for a
biome, then the number (`TooManyTrees`), then the lengths of `on` and `grows`
(`TreeTooLarge`, with the tree's name), then that each block was declared, air refused
(`UnknownBlock`, whose message now says a biome or a tree), then the form of each biome's name
(`InvalidName`), which need not be declared. `Declarations::trees`.

**`hive`** (layer 4). `WorldState` keeps the trees beside the biomes, built after them, since
`Trees::new` needs them; a reload replaces both. A biome that no module declared is a warning
in the log. `terrain_record` writes, only when there are trees, `biomes.trees` and for each
`tree.<name>.` and `trunk`, `height.min`, `height.max`, `spacing`, `on.<n>` (in the order of
the blocks' names, since ids change between runs), `grows.<biome>`, and with a crown
`crown.leaves`, `crown.shape` (0 ball, 1 cone), `crown.radius` and, for a cone, `crown.height`.
A tree has at most 8 + 16 + 64 of them and a biome 14, so 256 of each and the layout's 3 are
26 115 settings; the format holds 65 535.

**The sandbox.** The trees live in `trees.rs`, apart, to become a mod. Four blocks after the
others, in every world: `sandbox:wood`, `leaves`, `needles`, `cactus`. Their textures come
from the same pack: `trunk_side` and `trunk_top`, `leaves`, `leaves` recolored darker and
bluer, `cactus_side`, `cactus_top` and `cactus_inside` (bottom), all opaque. The biome
`sandbox:forest` has climate (0.50, 0.82), land 74 ± 18, wavelength 200, 4 octaves, roughness
0.45, and grass / dirt / stone; it takes 13 % of the land and is first met 62 blocks from the
start. The implementer tunes by eye and records:

| | trunk | crown | spacing | on | density |
|---|---|---|---|---|---|
| oak | 7–10 wood | ball 3, leaves | 5 | grass | forest 40, plains 1.5 |
| pine | 10–15 wood | cone 3 × 8, needles | 4 | grass, frost, stone | tundra 5, mountains 4, forest 4 |
| cactus | 2–4 cactus | none | 6 | sand | desert 2 |

Parameter `sandbox:trees`, 0..=2 (1), only in the world `biomes`.

Native and web run the same code. Dimensions and structures that move: trees belong to one
definition. Two mods: trees add up; the layout has one owner (ADR 0049). Recording: trees
follow from the definition, as the land does.

Dependencies: none.

## 1. fix(api): limit names to 128 bytes
- Status: done
- Changes: issue 59: a long name can panic the engine as the terrain is recorded, and trees
  add more such names. `is_valid_name` in `hive-world` and its twin in `hive-api` refuse
  names above 128 bytes, for every kind of declaration; `SetupError`'s text says so, and
  shows only the start of a name that long.
- Tests: 128 bytes pass and 129 do not, in both (the test in `convert.rs` compares them); a
  module that declares a block or a biome of 65 520 bytes gets a `SetupError`; a save that
  names such a block is refused as damaged.
- Decisions:
  - The limit is a private `MAX_NAME_LEN` in `hive-world`'s `name.rs` and another in
    `hive-api`'s `setup.rs`: the two rules are already twins that a test of `hive` compares,
    and no caller needs the number.
  - It counts the bytes of the whole name, namespace and `:` included, as the format's limit
    on a string does.
  - `RegistryError::InvalidName`'s text states the limit too, or it would be wrong; it still
    shows the name whole, as a game only sees the `SetupError` made of it.
  - `SetupError::InvalidName` shows a name of more than 128 bytes as its first 32 characters
    (not bytes: a refused name may hold any text) and its length. The other variants carry
    names that passed the rule.
  - A save that names a parameter or a block above 128 bytes, which `Base` could write, is now
    damaged: the same rule reads them, and no real name comes near it.
  - The fixture module of `module_game/tests.rs` takes as many memory pages as its reply needs,
    since one of 64 KiB does not hold a name of 65 520 bytes.

## 2. feat(worldgen): grow trees across the borders of chunks
- Status: done
- Changes: `trees.rs`, `columns.rs`, `biomes.rs`, `generator.rs` (`Land`, the encoding), the
  crate docs, `load/trees` and `load/trees-none`, fingerprint cases (a border through a
  crown, a corner of four chunks, negative and far positions, the cactus); a bench
  `load/trees-many`, reported in the commit body with no target: 30 kinds in the forest, all
  of density 40, trunk 7–10, ball 3 and on grass, with spacings of 4 to 8 in turn; in `hive`,
  `convert.rs` passes no trees and `streaming.rs` records them; ARCHITECTURE.md.
- Tests: the orders of "Done when"; chunks equal a slow version written block by block from
  every tree of the area; no two trees nearer than their spacing, and each candidate that
  gave way has a stronger one near; trees stand only on `on` and in their biomes; the number
  grows with the density and the factor; no block of the land is replaced; a crown below its
  trunk's base over a cliff is whole; a new kind of tree changes nothing beyond its reach and
  spacing; clamping, NaN, repeated and unknown biomes; without trees or with factor 0,
  chunks, record and definition are those of M20; the ends of the world; the bytes
  round-trip; the record changes with each setting and not with the order of declaration, and
  256 biomes and 256 trees at their limits are recorded, written and read back; the stores
  keep to both limits, and chunks are equal when they are full; no tree on a surface of air.
- Decisions:
  - `columns.rs`'s store is `Store<V>`, with `Columns = Store<Column>` so that the stages keep
    their names. What an entry weighs is a trait, `Weigh`: the length of a list of candidates,
    0 for a column of heights, which only the number of columns bounds. The candidates and the
    trees are two stores in `TreeStores`, each with the plan's limits.
  - A candidate (strength, x, z, ground, height, tree index) is 32 bytes, not the plan's some
    48, so each store holds at most about 8 MB; the number of entries is the plan's.
  - One `BiomeField`, built by `Generator::new` and shared by the biomes stage, the tree stage
    and `ground`, so the biomes stage no longer builds its noise for each column it misses and
    no longer reads its own seed from the context: `Generator::new` derives it from the same
    name, `BiomeStage::NAME`.
  - The surface and soil of a column are `Biome::top`, and the bounds of the ground are
    `ground_bounds`, both in `biomes.rs`, used by both stages.
  - `Generator::new` clamps the whole definition first, so that a factor of 0 and an empty
    list leave no tree stage.
  - `Trees::new` sorts a tree's repeated biomes by density before adding them, so that the sum,
    which is not associative in `f32`, does not depend on the order given. A density is clamped
    before it is added, so that a NaN or a negative one counts as 0.
  - `Trees` derives `Default`, the empty list, which needs no biomes.
  - The encoding of a definition of biomes is size, blend, factor, biomes, trees. A tree's
    crown is a byte (0 none, 1 ball, 2 cone) before its leaves and sizes.
  - The terrain record writes the surfaces `on.<n>` in the order of the blocks' names and
    `crown.shape` 0 for a ball, 1 for a cone, as the plan says; densities add `0.0` as the
    other numbers do.
  - The offsets of the cells a candidate looks at are worked out once in `TreeStage::new`,
    from the largest spacing, nearest first.
  - Fingerprint cases of trees are the four biomes of M20 (no forest) with oaks in the plains,
    denser than the sandbox's so that they meet borders; the chunks were found by a search.
    Their kinds `Border` and `Corner` check that leaves reach the edge of a chunk with no
    trunk block in it, and `Trees` that the blocks are there; the older hashes are unchanged.
  - The slow reference of the tests works out every candidate of the 5×5 chunk columns from the
    plan's formulas, with positions relative to the chunk, so it also serves the ends of the
    world.
  - Benchmarks on the development machine (`cargo bench -p hive-worldgen`, ms, before -> after
    for those of M20): `load/hills` 72.9 -> 74.5, `load/biomes` 161.2 -> 162.9,
    `load/trees-none` 169.0, `load/trees` 188.8 (1.12 times), `load/trees-many` 329.6 (no
    target).

## 3. feat(api): let games declare trees
- Status: done
- Changes: `hive-api` (`tree.rs`, `terrain.rs`, `setup.rs`, the wire, `ABI` 3); `hive`
  (`convert.rs`, `module_game.rs`, `world.rs`, `simulation.rs`, the reload); callers of
  `BiomeLayout`; ARCHITECTURE.md, contract 6.
- Tests: each refusal of `Setup::tree`, also when a module's bytes carry it; an unknown biome
  is accepted; the encodings; linked and hosted games get the same world; a reload with equal
  trees keeps chunks and edits, one with a changed tree regenerates, and changing it back
  brings the edits back; an edit of a tree across a border survives a save.
- Decisions:
  - `Growth`, `Crown` and `CrownShape` are in `tree.rs` with `TreeDef`; a tree is plain data with no
    constructor, as `BiomeDef` is.
  - `Setup` repeats the limits of `hive-worldgen` (256 trees, 16 surfaces, 64 biomes) as private
    constants: `hive-api` depends on no engine crate.
  - A malformed biome name is `InvalidName` with the biome's name, not the tree's, since that is the
    text to fix. Only its form is checked, so a `hive:` name is accepted and then warned of as one
    no module declared.
  - The new errors cross as tags 13 (`TooManyTrees`) and 14 (`TreeTooLarge`); `[u8; 2]`, the
    heights, is its two bytes; `CrownShape` is a byte, 0 ball or 1 cone, before its sizes.
  - `UnknownBlock`'s message says "the biome or tree", since it carries only the name.
  - The engine's trees are a field of `WorldBiomes`, built by `engine_biomes` after the biomes:
    without biomes there is nowhere to keep or grow one, and one reload replaces both.
    `WorldState::reload` and `with_biomes` take the trees beside the biomes.
  - The warning of an unknown biome is one line for each tree and biome, from
    `convert::unknown_biomes`, only where there is a client to log it, as for equal climates.
  - The sandbox passes `trees: 1.0` until step 5 adds its parameter; it declares no tree, so the
    engine takes it as 0.
  - The module fixture grows a tree with the option `tree` (its trunk's height) and cuts blocks with `chop` (`x:y:z;...`), which is how a hosted game's test edits a
    tree it found. The test of a reload compares the trees' blocks, and that of equal trees also
    the versions of the chunks.

## 4. feat(sandbox): add wood, leaves, needles and cactus
- Status: done
- Changes: the seven textures and `CREDITS.md`, `Blocks`, sounds, echo, `saving.rs`
  (`choices`), README.
- Tests: ids of the old blocks unchanged; every block has a color, a texture, a sound and a
  place in the echo; each new one can be saved as chosen.
- Decisions:
  - The seven textures are named after their block and face, as grass's are: `wood_side`,
    `wood_top`, `leaves`, `needles`, `cactus_side`, `cactus_top` and `cactus_bottom`, declared
    after the old eleven in the order `wood_top`, `wood_side`, `leaves`, `needles`,
    `cactus_top`, `cactus_side`, `cactus_bottom`. Wood's bottom is its top; the files are the
    pack's without the alpha channel, which is full in all of them.
  - `needles` is `leaves` with red at 55 %, green at 62 % and blue at 95 %, chosen by eye beside
    `leaves` and `grass_top`.
  - The textures of the four blocks are declared by `plant_textures`, since `Blocks::declare`
    passed clippy's limit of lines.
  - The flat color of wood and cactus is the mean of the side, the face mostly seen; those of
    leaves and needles the mean of their one texture.
  - In `Materials::declare`, brick's and grass's materials are now named, so that leaves and
    needles can copy grass's.

## 5. feat(sandbox): a forest, pines and cacti
- Status: done
- Changes: `sandbox-game` (`biomes.rs`, `trees.rs`, `terrain.rs`, `lib.rs`); the launcher (the
  scene `forest`); README, CLAUDE.md (the scenes). The commit body has the desktop and web
  benchmarks before and after.
- Tests: the declared biomes, trees and parameter; each kind of tree is found near the start;
  the column of the start and those the body covers have no tree; a player walks under an oak
  on flat ground; the slider at 0 leaves no tree; an old save of the world opens; the scene
  linked and hosted.
- Decisions:
  - The trees are declared by `trees.rs`, after the biomes, with the values of the plan's table:
    the pictures showed no reason to tune them.
  - The forest's map color is (0.10, 0.38, 0.16) in sRGB, a darker green than the plains', for
    its crowns. `biomes.rs` declares each biome through a function in place of a closure, since
    with a fifth `declare` passed clippy's limit of lines.
  - `sandbox:trees` is declared between `sandbox:biome_blend` and `sandbox:view_distance`, with
    the other sliders of the land.
  - The scene `forest` is a new `Opening::Forest`, as `mountains` and `sky` are: the view is the
    game's (`terrain::FOREST`), and the launcher only names it, so `--view` still goes over it.
    It does nothing outside the biomes.
  - `FOREST` is (-179.5, 79.62, 80.5), looking west and up a tenth: the eyes of a body standing
    on the ground at y = 77 there, 79.5 blocks west of the start, chosen by looking at pictures.
  - The kinds of tree are "near the start" if within 384 blocks of it, the default view
    distance: oaks and pines at (-200, 80), cacti at (-20, 320), found by a search (the nearest
    is some 260 blocks away).
  - The walk under an oak searches the forest for an oak whose row two columns from the trunk is
    flat and clear, so that it does not depend on where one tree is.
  - An old save of the world is made by a game declaring M20's nine blocks, four biomes and four
    sliders, which asks for that world, builds a brick in it and saves M20's game-state bytes.
    The brick is needed, since a terrain's record is written only with its edited chunks: the
    save then holds the record without trees. The test sees it open, with the brick out of view,
    as the plan says of what was built in M20's world. (From the review: the first version
    requested no world, so its save had no record.)
  - Benchmarks on the development machine (RTX 3060), before is `Base` (5d3f3f3), runs
    alternated. Desktop, `--benchmark --world biomes`, 2 runs each, before -> after: work 99th
    percentile 0.63, 0.64 -> 0.72, 0.71 ms; work mean 0.36 -> 0.42 ms; `loaded` 1.19 -> 1.22 s;
    meshes 1.9 -> 4.8 MiB; triangles 96k -> 248k; `gpu.scene` 0.074 -> 0.122 ms. Web, medians:
    hills (8 runs each) work mean 0.58 -> 0.58 ms, work 99th 2.5 -> 2.5 ms, page 99th
    3.45 -> 3.45 ms, `loaded` 0.96 -> 1.07 s (runs 0.56 to 1.08 -> 0.98 to 1.14 s); biomes
    (3 runs each) work mean 0.54 -> 0.58 ms, work 99th 2.5 -> 2.5 ms, page 99th 2.7 -> 3.0 ms,
    `loaded` 0.95 -> 1.07 s.
  - `terrain` and `mountains` rendered at `Base` and now are the same files, byte for byte.
