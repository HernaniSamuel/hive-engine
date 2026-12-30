# Plan: M20 Land biomes

Status: Approved
ADRs: 0049, 0050 (builds on 0012, 0019, 0025, 0031, 0033, 0036, 0043)
Implementer model: sonnet
Base: 1270b97
Goal: a game declares biomes as data; the engine places them by climate and blends
the land where two meet.

You see:
`cargo run -p sandbox -- --world biomes`, or `?world=biomes` on the page, opens a world
of plains, desert, mountains with snow at the top and tundra. Fly from one to the other
with no seam. Beside the map of the chunks, a map of the biomes shows some 4 km around
the camera, far beyond what is loaded. Sliders change the seed, the size of the zones and
the width of the blend. Agents screenshot the new scenes `biomes` (a border between
biomes, no panel) and `biome-map` (the same with the panel, at the size of `panel`), also
with `--hosted`.

Done when:
- Every committed hash of a chunk is unchanged and `GENERATOR_VERSION` is still 1; new
  cases of biomes give the same hashes on native and in `worldgen-wasm`.
- `load/hills` (step 1: one thread generates the 9171 chunks within 13 of the centre)
  takes at most half of its time before step 1. Prototype, blocks written: 271 → 82 ms.
- `load/biomes` (step 3: the same chunks, of the biomes in the table below, seed 7, size
  1024, blend 0.12) takes at most the time `load/hills` had before step 1. Prototype: 165
  against 271 ms, with 29 % of the columns in mountains.
- `node scripts/web-benchmark.mjs benchmark` (hills, three runs each, medians): `loaded`
  and the 99th percentile of a frame's work are no worse than on `Base` beyond the spread
  of the runs. The same with `world=biomes` is reported, with no target.
- Across biome borders the height never jumps (test, step 3), and a biome added far away
  in climate changes no bit of a column (test).
- The scenes `terrain` and `mountains` are pixel by pixel those of `Base`; `streaming`
  and `panel`, whose panels show measured times, are the same to the eye but for those.
  The reference images pass unchanged; the committed save opens with its edits.
- `scripts/check.sh` passes.
- Manual: the owner flies across all four biomes on desktop and in a browser, reads the
  map, moves the three sliders, builds something, restarts and finds it.

Out of scope:
- Trees: M21. Sea, rivers, beaches, the region map: M22. Caves, ores, small plants: their
  roadmap items.
- Existing worlds that keep the biomes they were born with (ADR 0049), and choosing which
  biomes a dimension has: "Mods and entities".
- A game asking for the biome of a place: a new import, with its first user.
- A tint by biome (ADR 0039); a sky or sounds that follow the biome.
- Sending all chunks of a column to one Web Worker: only if the web's numbers ask.
- Floating tips of far mountains (issue 27): level of detail.

Defaults taken without asking:
- The window and the page go on opening `terrain`. The world `biomes` has a save of its
  own, as each world has.
- The border between two surfaces and the snow line are sharp, not scattered.
- Textures are 16×16, drawn by a script that is not committed, like `scorched.png`. No
  key chooses the new blocks; the middle button copies them. Sand, snow and frost sound
  and echo as dirt, sandstone as stone.
- A setting out of range is clamped and a NaN becomes the minimum, as in `TerrainDef`.
- No reference image: nothing new is drawn by `hive-render`.

## Design

**`hive-worldgen`** (layer 2).

```rust
pub struct WorldGenDef { pub seed: u64, pub land: Land } // Clone, no longer Copy
pub enum Land {
    Hills(TerrainDef),
    Biomes { layout: BiomeLayout, biomes: Biomes },
}
pub struct BiomeLayout {
    pub size: f32,  // wavelength of the climate's first octave, blocks, 64..=65 536
    pub blend: f32, // in units of climate, 0.01..=1
}
pub struct Biomes(Arc<[Biome]>); // new() clamps, sorts by name, panics unless 1..=256
                                 // biomes, none repeated: its caller has checked
pub struct Biome {
    pub name: String,
    pub temperature: f32, pub humidity: f32, // 0..=1
    pub land: TerrainDef,
    pub high: Option<HighGround>,
}
pub struct HighGround { pub from: f32, pub surface: BlockId, pub soil: BlockId }
pub struct Ground { pub height: i64, pub biome: Option<usize> } // index in Biomes
impl Generator { pub fn ground(&self, x: i64, z: i64) -> Option<Ground>; }
```

`from` is a height, -65 536..=65 536: a column at least that high uses the two blocks of
`high`. `ground` works out that one column, neither reading nor filling the kept ones
below; it is `None` for a generator made by `with_stages`.

`Hills` runs the stage `hive:terrain` as today. `Biomes` runs `hive:biomes` instead, with
stage seed `S`, all in `f64`:
- Temperature and humidity are `clamp(0.5 + 0.9 * noise, 0, 1)`, each a `Fractal` of 3
  octaves, roughness 0.5 and wavelength `size`, seeded `stage_seed(S, "temperature")` and
  `stage_seed(S, "humidity")`. 0.9 spreads the noise, which keeps near 0; in the
  prototype 1 % of the land was clamped.
- A biome's noise is a `Fractal` of its `land`, seeded `stage_seed(S, name)`. A biome
  name has a `:`, so it is never one of the two above.
- Weights as in ADR 0050, summed in the order of names, skipping those of 0; a tie for
  the nearest goes to the first name. The mean of `base_height + amplitude * noise` is
  clamped to the lowest and highest of the heights that weigh, against rounding, then
  floored.
- Surface, soil, `soil_depth` and rock are the nearest biome's.

**Kept columns** (`columns.rs`), for both lands. `Column` holds the 1024 heights of a
chunk's columns (`i32`), the biome of each (`u8`), and the lowest and highest height: 5
KB. A `Generator` keeps the 1024 made last, first in, first out, in a `Mutex` around a
`BTreeMap` by chunk x and z: 5 MB, more than the 1009 columns that view distance 16 can
hold. The lock is held to look up and to insert, not to compute, so two threads may make
the same one. The stage first uses the bounds of all heights, as today, then the
column's own: above the highest it writes nothing; below the lowest, less the deepest
soil of the biomes concerned (all of them, then the column's), it fills with rock, if
those biomes share one; if not, it goes on. An owed order (ADR 0045) keeps its terrain's
generator alive, so `request` empties the store of the generator it replaces: what is
left is what the jobs still to run make. The rule in `stage.rs` that a stage keeps no
state becomes: none that changes what it writes.

In a Web Worker each job decodes a generator of its own, which would keep nothing.
`GenerateChunk::decode` (`streaming.rs`) keeps the last definition and its generator in a
static and reuses it when equal. Each worker then makes a column once: 1765 columns
instead of 529 with 4 workers in the prototype, against 4585 with nothing kept.
`WorldGenDef::encode` writes the biomes too.

**`hive-api`** (layer 5's contract; ABI 2). `Land`, `BiomeLayout` and `HighGround` as
above, with the API's `BlockId`; `Land::Biomes(BiomeLayout)` has no list, so `WorldGenDef`
stays `Copy`. `BiomeDef { name, color, climate: Climate { temperature, humidity }, land,
high }`. `Setup::biome(BiomeDef) -> Result<(), SetupError>` checks the name (valid, not
repeated, not `hive:`), then the number (`TooManyBiomes`), then that every block is air or
was declared in this setup (`UnknownBlock`, with the biome's name, as `UnknownTexture` has
the block's). `Declarations::biomes`. `StreamError::NoBiomes`.

**`hive`** (layer 4). `WorldState` keeps the engine's `Biomes`, their colors in the same
order, and joins them to the layout in `stream`; a reload replaces them, and equal ones
regenerate nothing. What a module declares is checked again as its other declarations are,
by the same `Setup` on the engine's side (`module_game.rs`): a list it refuses is a
`SetupError`, never a panic. `Biomes::new` is called only on a checked list that is not
empty. Two equal climates are logged as a warning at `init`. In
`terrain_record`, `Hills` keeps the nine names `terrain.*`, so existing saves find their
edits. `Biomes` writes `biomes.size`, `biomes.blend` and, for each,
`biome.<name>.` and `temperature`, `humidity`, the nine names of its land and, only with
`high`, `high.from`, `high.surface`, `high.soil`.

**The map** (`client/biome_map.rs`). In the window of the chunks' map, under it, a header
`Biomes`, only in a world of biomes; there `Chunks` starts folded, and the window scrolls
when taller than the screen. 128×128 samples, north up, one every 8, 16, 32 (default) or
64 blocks, each in its biome's color, shaded by the slope to the next samples; a mark on
the centre, a circle at the view distance, and a legend with the names. It is one egui
texture, made by 8 portable jobs of 16 rows each through `Generator::ground` (0.5 ms a
job by the prototype), only while unfolded. It is made again when the
definition, a biome's color or the scale changes, or when the centre is 8 samples from the
middle; the old picture stays, shifted, until all 8 are done, and results of an older
request are dropped. A screenshot with the panel runs a first pass of it, waits for the
map's jobs, and then takes the picture.

**The sandbox.** `TerrainWorld` gains which land it asks for, so flying, landing, editing
and flights work as in `terrain`. The biomes live in `biomes.rs`, apart, to become a mod.
Four blocks after the existing ones, in every world: `sandbox:sand`, `sandstone`, `snow`,
`frost` (white top, frosted side, dirt under it). The values start from the prototype's;
the implementer tunes them by eye and records them:

| | climate (t, h) | base ± amplitude, wavelength, octaves, roughness | surface / soil / rock |
|---|---|---|---|
| plains | 0.55, 0.60 | 68 ± 10, 220, 4, 0.45 | grass / dirt / stone |
| desert | 0.85, 0.20 | 72 ± 16, 140, 3, 0.40 | sand / sandstone / stone |
| mountains | 0.35, 0.35 | 150 ± 130, 420, 6, 0.50 | stone / stone / stone; snow / snow from 170 |
| tundra | 0.12, 0.60 | 70 ± 14, 260, 4, 0.45 | frost / dirt / stone |

The benchmark `load/biomes` keeps the table's values whatever the tuning, so that its
numbers stay comparable.

Parameters: `sandbox:seed`, `sandbox:biome_size` 256..=8192 (1024), `sandbox:biome_blend`
0.01..=0.5 (0.12), `sandbox:view_distance`. The camera starts above 280, the highest
ground, where two biomes or more are in view. The saved state's world byte is 3.

Native and web run the same code; only the reuse of the worker's generator is the web's.
Dimensions and structures that move: a generator still belongs to one world. Large
scales: positions are `i64` until the noise, as in ADR 0024.

Dependencies: none.

## 1. perf(worldgen): keep the heights of a chunk's columns
- Status: done
- Changes: `columns.rs`, `streaming.rs` (`request` empties the old store), `terrain.rs`,
  `generator.rs`, `stage.rs` (the rule), `benches/generate.rs` (group `load`: a new
  generator each time, chunks nearest first around chunk (0, 4, 0)); ARCHITECTURE.md.
  The commit body has `load/hills` before (the benchmark on the old code) and after.
- Tests: hashes unchanged; chunks of a column give the same blocks in any order, from one
  generator or from new ones, and from several threads; the column's shortcuts equal the
  blocks computed one by one; the store never passes 1024, an evicted column comes back
  equal, and a new definition empties the old one's.
- Decisions:
  - `Column` holds only the heights and their bounds (4 KB, 4 MB full): the biome of
    each column, in the Design's 5 KB, comes with step 3, its first user.
  - The store (`Columns`, in `columns.rs`) belongs to the terrain stage and the
    `Generator` holds an `Arc` of it, rather than passing it through `StageContext`:
    the `Stage` trait stays as it was. A generator of `with_stages` has an empty,
    unused one.
  - The store is a `BTreeMap` with a `VecDeque` of its keys for the first-in,
    first-out order; asking for a kept column does not renew it. A key that two
    threads computed at once is queued once.
  - `Generator::forget_columns` (what `request` calls) and `Generator::kept_columns`
    are public: `hive` needs the first, and the test there that a new definition
    empties the old generator needs the second.
  - `generate/surface` calls `forget_columns` before each call, so that it still
    measures the noise that M6's 250 µs is about (111 µs after this step, 118 µs before);
    `sky` and `deep` do not, since they make no column.
  - `load/hills` orders the chunks by squared distance, then by offset, as
    streaming does, and builds the generator inside the timed pass. Sample size 10,
    criterion's least.
  - Measured `load/hills` on the machine of this step: 247 ms before, 73 ms after
    (0.29 of it).

## 2. perf(hive): reuse the generator of a worker's last job
- Status: done
- Changes: `streaming.rs`; ARCHITECTURE.md. The commit body has the web benchmark before
  step 1 and after this one.
- Tests: two jobs of one definition decode to the same generator, one of another does
  not, and each gives the chunk that its own definition gives.
- Decisions:
  - The "static" is a `thread_local!` (`LAST_DECODED` in `streaming.rs`), not a `static`
    with a lock: only a Web Worker decodes jobs outside tests, and it has one thread, so
    nothing needs sharing, and tests that decode other definitions on other threads cannot
    replace the entry between the two decodes of the test.
  - The entry is the clamped definition with its generator, since a `Generator` does not
    hold its definition; they are compared with `WorldGenDef`'s `==`, under which `-0.0`
    and `0.0` are equal and give the same blocks.
  - One entry, as the Design says: jobs of an old terrain (owed orders, ADR 0045) that
    alternate with those of the new one only lose the reuse.
  - A worker holds its last generator, up to 4 MB of columns, until a job of another
    definition arrives.
  - The test also decodes the first definition again after the second, to show that only
    the last one is kept, and compares each job's blocks with a generator of its own.
  - Web benchmark (`benchmark`, hills, release, 300 ticks, three runs, medians), before
    step 1 (`Base`) and after this step: `loaded` 1.03 to 0.99 s; work 99th percentile
    2.50 to 2.60 ms (runs 2.4-2.6 before, 2.5-2.6 after); work mean 0.54 to 0.61 ms;
    frame 99th percentile 10.20 to 10.30 ms; page 99th percentile 3.30 to 3.50 ms;
    `worldgen` per frame 0.183 to 0.123 ms, its longest frame 8.2 to 6.9 ms. Three more
    runs after it, since work mean and page had risen: `loaded` 0.95-0.96 s, work mean
    0.53-0.56 ms, work 99th percentile 2.50 ms, page 3.30-3.50 ms.

## 3. feat(worldgen): generate blended biomes
- Status: done
- Changes: `biomes.rs`, `Land` in `generator.rs`, `Generator::ground`, the encoding, the
  crate docs, `load/biomes`, new fingerprint cases (a border, a snow line, negative and
  far positions); in `hive`, `convert.rs` wraps today's definition in `Hills`,
  `terrain_record` names both lands, and `streaming.rs` clones the definition where it was
  copied; ARCHITECTURE.md.
- Tests: along lines over four seeds that cross borders, the height before flooring
  changes by less than 0.01 over 0.001 block (the prototype's steepest slope is 4.2);
  one biome alone gives `floor(base + amplitude * noise)`; the order given changes
  nothing; adding a biome leaves equal, bit for bit, every column where it weighs
  nothing, and changes some other; `ground` agrees with the generated chunk; blocks above
  and below `high.from`; two rocks under a border; clamping and NaN; the ends of the world
  do not overflow; the bytes round-trip; the record of `Hills` is the old one, and that of
  `Biomes` changes with each setting.
- Decisions:
  - `biomes.rs` holds the data (`BiomeLayout`, `Biomes`, `Biome`, `HighGround`), the
    field of noise (`BiomeField`) and the stage (`BiomeStage`), its tests in
    `biomes/tests.rs`; `Land` and `Ground` are in `generator.rs`, as the step says.
    `Biomes::as_slice` is the only way to read the list: what `Ground::biome` indexes.
  - `BiomeField` builds the noise of the climate and of each biome. The stage makes one
    for each column it computes, from the context's seed, as the hills build theirs; the
    generator keeps one, and for the hills a `Terrain` and its noise (`Survey`), so that
    `ground` builds no noise per call (the map of step 7 asks for thousands).
  - A `Column` of the hills has biome 0 in every column, unread, so that one type and one
    store serve both lands.
  - The shortcuts' soil depth and shared rock are `Underground`, worked out once for
    all biomes and, only when a chunk is below the column's lowest height, for the
    biomes of the column.
  - `Biomes::new` does not check that a name is `namespace:name`: the Design gives its
    panics, and step 4's `Setup::biome` checks names. `Biome::name` says why it matters
    (a name without `:` could be that of a climate noise).
  - The bytes of a definition: the seed, a byte naming the land, then the hills'
    settings as before, or the layout, a `u16` count and, for each biome, its name with a
    `u32` length, climate, land, a byte for `high` and, with it, its three values.
    `TerrainDef::encode` and `decode` now serve both.
  - The terrain record names a biome's land `biome.<name>.amplitude` and so on: the nine
    names without their `terrain.` prefix. A name has no `.`, so no two settings can
    share one.
  - The fingerprint cases of biomes use the Design's table with `test:` names, seed 7,
    size 1024 and blend 0.12: a border of desert and plains, a snow line, mountains and
    plains at a negative position, and plains and tundra beyond `i32`. They have a kind
    of their own, `Mixed`, which checks the blocks on top of the chunk's ground. The
    chunks were found with `Generator::ground`.
  - The continuity test uses the Design's layout, size 1024: smaller zones make a
    narrower blend and steeper slopes (at size 128 the height changes by more than 0.01
    over 0.001 block). It samples two lines of 8000 blocks for each of four seeds, and
    bisects to every change of biome.
  - `generate/surface` 111 us, `load/hills` 73 ms and `load/biomes` 161 ms on the machine
    of this step, against the limit of 247 ms; 29 % of a sample of columns around the
    origin are in mountains.
  - From the review: `ground` of the hills is tested against the top blocks of generated
    chunks, and the clamp of the mean against three flat biomes of one height, whose
    weighted means otherwise round below it in places.
  - The doc of `CAPACITY` (`columns.rs`) now says that the 1009 columns are those within
    view distance 16 and two more, where chunks stay until they unload: a finding of the
    review of step 1.

## 4. feat(api): let games declare biomes
- Status: done
- Changes: `hive-api` (`biome.rs`, `terrain.rs`, `setup.rs`, `world.rs`, the wire, `ABI`
  2); `hive` (`convert.rs`, `module_game.rs`, `world.rs`, `simulation.rs`, the reload);
  callers of `WorldGenDef`; ARCHITECTURE.md, contract 6.
- Tests: each refusal of `Setup::biome`, also when a module's bytes carry the bad list
  (a repeated name, one without `:`, 257 biomes, an unknown block); `NoBiomes` leaving
  the request in force; the encodings; linked and hosted games get the same world; a
  reload with equal biomes keeps chunks and edits in view, one with a changed biome
  regenerates, and changing it back brings the edits back; a changed color regenerates
  nothing; a save of a biome world opens with its edits.
- Decisions:
  - In `hive-api`, `BiomeDef`, `Climate` and `HighGround` are in `biome.rs`; `Land` and
    `BiomeLayout`, which cross every tick, are beside `WorldGenDef` in `terrain.rs`.
    `BiomeDef` has no constructor: the Design gives it as plain fields.
  - `Setup::biome` takes the `BiomeDef` by value, as the Design writes it. It keeps the
    ids of the blocks declared in this setup, as it does the textures', and a name of a
    known block that was not declared again is not one of them.
  - `SetupError::TooManyBiomes` and `UnknownBlock` are tags 11 and 12 on the wire,
    `StreamError::NoBiomes` is 2, and `Land` is a byte, 0 hills and 1 biomes, before its
    settings; `Declarations::biomes` goes after `sounds`. All under ABI 2.
  - `engine_world_gen` now returns a `StreamError`. The land is converted before the
    radius is checked, as the unknown block was, so `NoBiomes` comes before
    `RadiusTooLarge`.
  - The engine's list and its colors are one `WorldBiomes` in `convert.rs`, the colors
    sorted by name as `Biomes::new` sorts. Nothing but tests reads the colors until the
    map of step 7, so the field has an `expect(dead_code)` outside tests.
  - `convert::engine_biomes` panics on a block the registry lacks: every list has been
    through a `Setup` with these blocks (a module's through `redeclare`).
  - The warning of two equal climates is in the client only (`cfg(feature = "client")`):
    a headless build has no `log` dependency, and the gate `headless` lists those it may
    have, so a dedicated server is not warned. It compares the clamped climates, names
    each later biome with the first of its climate, and is logged when the world takes
    the list, at the start and at each reload.
    From the review: the warning and the docs of `BiomeDef` and `equal_climates` say
    that both biomes shape the height and only the first gives its blocks (ADR 0050),
    not that the later one is nowhere.
  - The fixture module gained the options `biomes` (names with flat heights), `color` and
    `land=biomes`. The bad lists are sent as hand-encoded `Declarations` from a module in
    the text format, since the fixture's own `Setup` would refuse them first.
  - A reload that declares no biome leaves the request in force (`NoBiomes`), and the
    reload test covers it.

## 5. feat(sandbox): add sand, sandstone, snow and frost
- Status: done
- Changes: the five textures, `Blocks`, sounds, echo, `saving.rs` (`choices`), README.
- Tests: ids of the old blocks unchanged; every block has a color, a texture, a sound and
  a hardness; each new one can be saved as chosen.
- Decisions:
  - The blocks have the ids 6 to 9, in the order sand, sandstone, snow, frost, and the
    textures `sand`, `sandstone`, `snow`, `frost_top`, `frost_side` follow `scorched`, so
    no earlier id moves.
  - The textures are 16×16 RGB PNGs from a seeded script that is not committed, looked
    at tiled and enlarged: sand is pale with slanting ripples, sandstone has wavering
    beds, the same on every face, snow is near white, frost's top a bluer white with tips
    of dead grass, and its side `dirt.png` under a ragged edge of the top.
  - The colors with textures off are the textures' means, frost's of its top: sand
    (0.84, 0.76, 0.54), sandstone (0.72, 0.58, 0.38), snow (0.94, 0.95, 0.97), frost
    (0.80, 0.85, 0.87).
  - The declaration of the textures and blocks moved from `Sandbox::init` to
    `Blocks::declare`: `init` passed clippy's 100 lines.
  - `echo::hardness` and `Materials::of` are `pub(super)`, for the one test that every
    declared block has a color, textures, sounds and a hardness of 0 or 1.
  - The README names the new blocks already, though no world has them until step 6.

## 6. feat(sandbox): a world of biomes
- Status: done
- Changes: `sandbox-game` (`biomes.rs`, `terrain.rs`, `lib.rs`, `saving.rs`); the launcher
  (`--world biomes`; `--benchmark` takes `--world terrain`, its default, or `biomes`, with
  each of its flights, still refuses the other worlds, and names `biomes` in the report;
  `world=<name>` in the page's address, with `benchmark` or without, which takes `terrain`
  and `biomes`, refuses others with a message, and names the save; the scene `biomes`);
  `scripts/web-benchmark.mjs` (the word `world=`); README, CLAUDE.md (the scene).
- Tests: the declared biomes and parameters; what `--benchmark` takes and refuses; the
  four biomes are all found within 4 km of the start; the player lands; the page's words
  match the desktop's options; the state round-trips; the scene linked and hosted.
- Decisions:
  - The world `biomes` is `Scenery::Terrain` too: `TerrainWorld` holds a `Shape`, the
    hills' four sliders or the biomes' two, beside the seed and the view distance, each
    a `Slider` (value and id). So flying, landing, editing, the flights and the restored
    state's first request need no second path.
  - The four biomes are declared in every world, as the blocks are: they are content,
    and a world of hills asks for none of them (a hills' record does not list them).
  - The scenes of the hills do nothing to the biomes: `mountains`, which would have
    replaced the world by hills, `blast` and the view of `sky` (140 high, inside the
    mountains) leave them at their start view. The option `octaves` is ignored there.
  - The values of the biomes are the table's: the pictures showed no reason to move
    them. Map colors, in sRGB and by eye: plains (0.36, 0.66, 0.24), desert (0.90,
    0.76, 0.38), mountains (0.52, 0.50, 0.50), tundra (0.78, 0.88, 0.95).
  - The camera starts at (-100, 300, 80) looking at (228, 126, 230): over tundra at
    height 70, with a mountain with snow ahead, desert to the right and plains around,
    seen with the default seed. At 300 the ground is 8 chunks below, so the window's
    player lands only with a view distance of 7 or more (the default is 12); below
    that it waits until the slider is raised.
  - `--benchmark`'s `--world` is taken out of the line before the other words, which
    keep their fixed order, as `--set` is. The report adds `, world biomes` after the
    flight and nothing for the terrain, so old reports compare. The page's report does
    not name the world.
  - The page writes its worlds out (`WORLDS` in `page.rs`), as it does its other
    defaults, since the game is not linked into it; a test compares them with the
    desktop. An empty or wrongly cased name is refused like any other.
  - The test of "four biomes within 4 km" reads top blocks through `hive`'s world at
    four places (found with `Generator::ground`), since the game may not depend on
    `hive-worldgen`; the snow stands for the mountains.
  - The hosted comparison takes the scene `biomes` with `editing` and `sky` (0 pixels
    differ). No reference image, as the plan says.

## 7. feat(hive): map the biomes on the debug panel
- Status: done
- Changes: `client/biome_map.rs`, `map.rs`, `panel.rs`, `debug.rs`, `streaming.rs` (the
  request's generator and centre), `screenshot.rs` (the wait); the scene `biome-map`;
  README, CLAUDE.md, ARCHITECTURE.md. The commit body has `ui` with the map open and
  folded.
- Tests: a sample has the color of the biome `ground` gives; north is up and east right;
  it is made again only for the reasons above; a late result of an old request is
  dropped; folded, or in a world of hills, no job is submitted; a reload that only
  recolors a biome recolors the map; the screenshot has the whole map; the job's bytes
  round-trip.
- Decisions:
  - The map's state is a `BiomeMap` in `PanelState`, not a field of `PanelData`:
    `DebugPanel::show` gives it what the world streams (`Source`, a copy of the
    definition with its generator, colors, centre and view distance) before the run,
    and the body of the header `Biomes` takes the results, asks again and draws. So a
    folded header submits nothing with no flag of its own, and the panel's other
    callers did not change.
  - A job is a `Band` of 16 rows. It works out one row and one column more, so that
    every sample has its slope with nothing shared between jobs, and returns two bytes
    a sample: biome and brightness. The color is applied when all 8 are in. A decoded
    job takes its generator from `streaming::decoded_generator`, so a worker builds no
    noise again.
  - The jobs share one group and each request has a number; a band of another number
    is dropped. A request is compared with the latest one, in the making or shown.
  - The shade is `1 + 0.35 * ((east - h) + (south - h)) / step`, between 0.6 and 1.4,
    so the light comes from the north-west and flat ground has the biome's color
    exactly. Both numbers are by eye.
  - The centre is the middle block of the stream's centre chunk. "8 samples from the
    middle" is on either axis. A new view distance only redraws the circle.
  - Colors are matched to the definition's biomes by name, since a reload replaces the
    world's list before the game asks for the land again; a name no longer declared is
    magenta.
  - A sample is 2 points, so the picture is 256 points wide, wider than the chunks'
    views. While it is shifted, what it does not cover is dark gray, and the mark,
    circle and shift use the scale of the picture shown, not the one just chosen.
  - `Biomes` starts as the chunks' map does in other worlds (folded under 1200
    points). `Chunks` starts folded at any width in a world of biomes. Only such a
    world's window has a scroll area, so that of the hills is laid out as before.
  - The scale is a choice on the map, not a setting: it has no name in `Values` and
    `copy state` does not list it. The map stays live while the metrics are frozen.
  - The screenshot waits after every run of the panel (`DebugPanel::finish_biome_map`);
    only the first has anything to wait for.
  - `WorldState::biomes` is no longer only for tests, and `Streaming::terrain_in_view`
    lends the request's definition, generator, centre and radius.
  - Tests read the uploaded texture from egui's output, and the whole screenshot is
    checked by counting the pixels of one cyan biome. The scroll test finds the window
    by the id egui 0.38 gives it.
  - `ui`, `--benchmark --world biomes --panel` on desktop, three runs each, per run of
    the panel (598 of them; the average a frame times the frames): 1.51-1.55 ms with
    the map unfolded and 1.49-1.50 ms with it folded (the header's default changed for
    the measurement only); longest 1.9-2.3 ms in both. On the web (`world=biomes
    panel`) the map is drawn from the workers' results.
