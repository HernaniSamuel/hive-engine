# Plan: M22a Sea

Status: Approved
ADRs: 0053, 0054 (builds on 0012, 0019, 0031, 0033, 0049 to 0052)
Implementer model: sonnet
Base: 2e4f86c
Goal: the world of biomes gets a sea, declared by the game, with beaches where the land meets
it.

You see:
`cargo run -p sandbox -- --world biomes`, or `?world=biomes` on the page, opens on a coast:
fly from the forest over plains and a beach to the ocean, with mountains that come down to the
water. The map of the biomes shows the sea, darker where it is deeper. Sliders set how much of
the world is sea (`sandbox:sea`; at 0 the world of M21 is back, with what was built in it), its
level and the size of the seas. Agents screenshot the new scene `coast` (a beach from a little
above it, with sea on one side and land on the other), `biomes`, `forest` and `biome-map`,
`coast` also with `--hosted`.

Done when:
- With no sea, every committed hash of a chunk is unchanged, `GENERATOR_VERSION` is still 1,
  and the sandbox's world with `sandbox:sea=0` is that of M21: the same definition and the same
  record in the save (tests, steps 1 and 4). New cases with a sea give the same hashes on
  native and in `worldgen-wasm`.
- `load/sea-inland` takes at most 1.3 times `load/sea-none`, and `load/sea-coast` at most 1.2
  times `load/sea-none-coast` (step 1; the prototype gave 1.22 and 1.07). The other `load`
  benchmarks stay within 5 % of `Base`.
- `cargo run --release -p sandbox -- --benchmark --world biomes` on the development machine, two
  runs each, alternated with `Base`. The recorded flight has fixed positions, which the default
  sea covers for the most part, so it is flown with other shares:
  - `--set sandbox:sea=0`, the world and path of `Base`: the 99th percentile of a frame's work
    and `loaded` are no worse than on `Base` beyond the spread of the runs (0.72 ms and 1.22 s
    at M21).
  - `--set sandbox:sea=0.2`, which starts on a coast (41 % of the view is sea), goes inland and
    comes back: at most 1.0 ms and 1.5 s.
- `node scripts/web-benchmark.mjs benchmark` (hills, three runs each, medians) is no worse than
  on `Base` beyond the spread of the runs; with `world=biomes`, `Base` and `set=sandbox:sea=0.2`
  are reported with no target.
- The scenes `terrain` and `mountains` are pixel by pixel those of `Base`. The reference images
  pass unchanged. The committed save opens with its edits.
- `scripts/check.sh` passes.
- Manual: the owner flies along the coast on desktop and in a browser, walks on the beach and
  on the water, follows the coast on the map with no dark strip ahead, moves the three sliders,
  and finds an old building again with `sandbox:sea` at 0.

Out of scope:
- Rivers and the region map: M22b.
- Water that is see-through, that flows or that one swims in: the roadmap's items "see-through
  textures" and "Liquids". Its look: phase 3.
- Kinds of ocean, islands of their own, plants under water; a climate that follows the sea: not
  planned (ADR 0053).
- A sea in the hills (ADR 0054). A sound of its own for water: "Liquids".

Defaults taken without asking:
- The camera of the world `biomes` starts elsewhere, since the old place is now sea. A player
  saved there stays where it was, over the water, and `player::walk` lifts it out if the ground
  covers it, as today.
- Land lower than the level, away from the sea, is a lake. The sandbox's sea is low enough (62)
  that it is rare.
- Where a biome has sand as its surface, what grows on sand grows on its beaches too: cacti on
  the desert's.
- The recorded flight (F and `--benchmark`) stays as it is, so that its numbers stay comparable;
  over the default sea it shows mostly water.
- No key chooses the water; the middle button copies it. It sounds and echoes as sand.
- No reference image: `hive-render` draws nothing new.

## Design

**`hive-worldgen`** (layer 2), new module `sea.rs`, with the sea's settings, noise and rules.

```rust
pub struct BiomeLayout { pub size: f32, pub blend: f32, pub trees: f32, pub sea: Option<Sea> }
pub struct Sea {
    pub level: f32,       // the top block of the water, rounded down; -65 536..=65 536
    pub share: f32,       // about how much of the world is sea, 0.05..=0.95; 0 or less: no sea
    pub size: f32,        // wavelength of its noise, in blocks, 64..=65 536
    pub coast: f32,       // blocks from the shore to land at its full height, 1..=4096
    pub depth: f32,       // of the open sea, in blocks, 1..=4096
    pub beach_height: u8, // blocks above the level that are beach, 0..=32
    pub water: BlockId, pub floor: BlockId, pub beach: BlockId,
}
pub struct Ground { pub height: i64, pub biome: Option<usize>, pub water: Option<i64> }
```

`WorldGenDef::clamped` turns a sea whose share is 0, negative or NaN into `None`, and brings the
rest into range, the level already rounded down.

**The field.** With `S` the seed of `hive:biomes`, the noise is `Fractal::new(stage_seed(S,
"sea"), size, 5 octaves, 0.5)`; no biome has a name without `:`. With `u = 1 - 2 * share`:

- `c = noise + 0.235 u + 0.09 u³`. The formula fits the measured quantiles of the noise: the
  part of the world under 0 is within 3 points of `share` from 0.05 to 0.95.
- `w = coast * 1.25 / size`, since the noise's slope where it is 0 is 1.25 / size at the
  median. `s(t) = t²(3 - 2t)`, with `t` clamped to 0..1.
- `c < 0`: the height is `level - depth * s(-c / 3w)`. The land's noise is not worked out, only
  the climate, for the biome.
- `0 <= c < w`: `level + (land - level) * s(c / w)`, with `land` the blended height, unfloored.
- Otherwise `land` itself, not computed again, so that its bits stay.

Then the height is floored to `g`, and the column has, in this order:

| | surface and soil | above |
|---|---|---|
| `g < level` | `floor` | `water` from `g + 1` to `level` |
| `g <= level + beach_height` and `0 <= c < w / 2` | `beach` | |
| otherwise | the biome's, high ground included | |

The rock and the depth of soil are the biome's everywhere. This is one function, used by the
biomes stage, the tree stage and `Generator::ground`. `Ground::water` is the level where `g` is
below it, and `None` if the water block is air; `Ground::biome` is still the nearest climate's.

**Kept columns.** `Column` gains one bit a column for the beach (`[u32; 32]`); water follows from
the height. `ground_bounds` takes the sea in: the lowest is at most `floor(level - depth)`, the
highest at least `level`.

**The stage `hive:biomes`** writes the water too. A chunk is left as air if it is above the
column's highest ground and, where the lowest is below the level, above the level. One that is
above the highest ground and whose top is at most the level is filled with water, without a look
at each block. The shortcuts for rock stay.

**The stage `hive:trees`** refuses a candidate whose ground is below the level, whatever its
`on`; a beach refuses it by its block, as any surface. Crowns are written over air alone, so
water stays.

**`hive-api`** (the contract; ABI 4), new `sea.rs`: `SeaDef`, the fields of `Sea` with the API's
`BlockId`, `Copy`; `BiomeLayout::sea`. `World::stream` refuses the first of `water`, `floor` and
`beach` that was not declared (`StreamError::UnknownBlock`), after `NoBiomes` and whatever the
share; air is accepted. On the wire an option is a byte and then the struct.

**`hive`** (layer 4). `convert.rs` passes the sea on. `terrain_record` writes, only where there is
a sea, `biomes.sea.` and each of `level`, `share`, `size`, `coast`, `depth`, `beach_height`,
`water`, `floor`, `beach`: nine more, so the most settings of a record are 26 124.

**The map of the biomes** (`client/biome_map.rs`). A sample gains its depth, a byte: 0 for land,
else the blocks of water, at most 255. A wet sample has the color of the water block in the
registry times `1 - 0.5 * min(depth / 64, 1)` and always the brightness `FLAT`; a dry one next to
it takes its slope to the top of the water, not to the bed. The legend gains the water block's
name under the biomes. The color is part of the request's key. With issue #60: the picture is
made of 152×152 samples, 12 more on each side than the 128 shown, in 8 bands of 19 rows, and is
drawn half a sample to the north and west, so that the camera's sample is centred under the mark.
It is still asked for again 8 samples off (`REMAKE_AFTER`); the other 4 cover the half sample and
the way flown while the new picture is made. That is 41 % more samples.

**The sandbox.** A fourteenth block after the others, in every world: `sandbox:water`, with the
pack's `water` tile (2.3 KB, without its alpha channel). `terrain.rs` asks for:
level 62, share 0.4, size 3000, coast 160, depth 30, beach height 2, bed and beach of sand.
Parameters, only in the world `biomes`, after `sandbox:trees`: `sandbox:sea`, 0..=0.95 (0.4);
`sandbox:sea_level`, 0..=128 (62); `sandbox:sea_size`, 512..=8192 (3000).

With the default seed, the prototype has a coast near x = 560, z = 300: sea to the north-west,
desert to the north, mountains to the north-east and on the shore to the west, forest near
(840, 700). The implementer picks by pictures `BIOMES_START` (at y = 300, near there, the sea and
the land both within 300 blocks), `FOREST` and the view of `coast`, and records them.

Native and web run the same code. No y limit is assumed: the sea is at a height, and chunks far
above and below it take the shortcuts. Recording: the sea follows from the definition.

Dependencies: none.

## 1. feat(worldgen): give the biomes a sea
- Status: done
- Changes: `sea.rs`, `biomes.rs`, `columns.rs`, `trees.rs`, `generator.rs` (`Ground`, the
  encoding), the crate docs; the benches `load/sea-inland` and `load/sea-none` (centred on chunk
  (-60, 4, 0)), `load/sea-coast` and `load/sea-none-coast` (on (20, 4, 0)), with the biomes of
  `load/trees`, no trees and the sandbox's sea; fingerprint cases (a shore, the open sea, a tree
  by the water, negative and far positions); `hive` passes no sea and records it;
  ARCHITECTURE.md.
- Tests: chunks equal a slow version written block by block from `ground`; the height never jumps
  across the shore and the coast's inner edge; land beyond the coast keeps its
  heights, bit for bit, and its blocks where no tree is declared; the share
  measured over a wide area is within 5 points of that asked, for 0.1, 0.4 and 0.8; no water
  above the level nor over ground at or above it, and no air under it; chunks wholly of water,
  and those the level crosses; a level at a chunk's first and last block, and below y = 0; a low
  biome far from the sea is a lake; beaches only near the shore; no tree under water, also with
  an empty `on`; clamping, NaN, a share of 0; without a sea, the
  chunks and the save's record are as before; the encoded definition, which gains a byte saying
  whether there is a sea, round-trips with and without one; the record changes with each
  setting.
- Decisions:
  - `sea.rs` holds the public `Sea` (clamping, encoding) and the private `SeaField` (noise,
    shift, width, the rules of the height and of being near the shore). `BiomeField` owns the
    field, so the plan's "one function" is `BiomeField::at`, which returns a new `Spot`
    (height, biome, beach), with `BiomeField::top` for the surface and soil: the biomes stage,
    the tree stage and `Generator::ground` all go through them. `BiomeField::unfloored` is now
    for tests alone.
  - `BiomeField::sea_over(height)` is the one test of "under water" (the ground below the
    level); `Ground::water` also filters out a water of air. The tree stage refuses by height
    alone, so a water of air grows no trees on its dry bed.
  - A share that is infinite clamps to 0.95 like any other too large; a NaN level becomes
    -65 536, the minimum, and the level is floored after it is clamped.
  - `Column` keeps the beach as `[u32; 32]`, bit x of word z, and `Column::new`'s closure
    returns a third value, so the terrain stage passes `false`.
  - `ground_bounds` takes `Option<Sea>` and is still shared with the tree stage, whose two
    shortcuts stay right with wider bounds.
  - The chunk shortcut for water is taken only when the chunk is above the column's highest
    ground and its bottom is at most the level: that already implies the lowest ground is below
    the level, so it is not tested.
  - On the wire of `WorldGenDef`, after the factor on the trees: a byte (1 with a sea), then
    level, share, size, coast and depth as `f32`, the beach height as a byte, and water, floor
    and beach as block ids.
  - In the record, the beach height is `U32`, the other numbers `F32`, the blocks by name,
    air included.
  - The slow version of the tests takes height and water from `Generator::ground`, which has no
    beach, so it works out `c` from the noise and the plan's numbers itself.
  - The share is tested as the part of 400x400 samples with `c < 0` (the field), over three
    seeds, not as the part of the ground under water, which the biomes' heights also move.
  - Fingerprint cases have a new `Kind::Sea` (blocks that must be in the chunk) and block
    `test:water`, id 12; their chunks were found by searching `ground`. The tree by the water is
    cacti on a beach: with the level at 62, no chunk that holds water held a trunk of the other
    kinds near the places searched.
  - Benchmarks: `bench:water` is a twelfth block of `tree_blocks`; `load/sea-none*` is the world
    of `load/trees-none` around another centre. The bench asserts the part of each view's chunk
    columns that is wet (below 10 % inland, 20 to 80 % on the coast; measured 0 % and 37 %).

## 2. feat(api): let games ask for a sea
- Status: done
- Changes: `hive-api` (`sea.rs`, `terrain.rs`, the wire, `ABI` 4); `hive` (`convert.rs`);
  callers of `BiomeLayout`; ARCHITECTURE.md, contract 6.
- Tests: the refusal of each unknown block, also with a share of 0, linked and through a module's
  bytes; the encodings, with and without a sea; linked and hosted games get the same world; edits
  made without a sea come back when it is taken away; an edit of the water survives a save.
- Decisions:
  - `SeaDef` is in `hive-api`'s new `sea.rs` with no clamping of its own and no default: the
    engine's `Sea` brings it into range, as for every other setting of a definition.
  - `convert::engine_sea` checks water, floor and beach in that order, after `NoBiomes`, before
    the share is looked at. Air is id 0, which every registry has, so it needs no case.
  - The record of a sea was written in step 1, so this step changes nothing in `streaming.rs`
    but its tests and a `sea: None`. The sandbox passes `sea: None` until step 4.
  - The module fixture gains the options `sea` (the share; level 2, size 64, coast 16, depth 6,
    beach height 1, so that the streamed area has sea and land) and `sea_unknown` (which of the
    three blocks is undeclared).
  - The fixture now counts a refused stream among its refused ids, which is how the refusal is
    seen through a module's bytes: it has no other way to report one.
  - The refusal is tested linked in `streaming.rs` and hosted in `module_game/tests.rs`. The toy
    engine of `hive-api`'s `remote` tests does not check the sea's blocks: it is not the engine,
    and the sea's bytes are pinned by `wire/tests.rs` and crossed by the hosted tests.

## 3. feat(hive): show the sea on the map of the biomes
- Status: done
- Changes: `client/biome_map.rs`, issue #60 included; README; ARCHITECTURE.md.
- Tests: the samples of a coast against `ground`; the depth's byte at 0, 1, 255 and beyond; a wet
  sample is `FLAT`, and a dry one beside it is shaded to the water's top; the picture covers the
  whole square at every shift up to 11 samples; the
  camera's sample is under the mark; the bytes round-trip.
- Decisions:
  - `SHOWN` (128) is the square on the screen and `SIDE` is `SHOWN + 2 * MARGIN` (152), so
    `EXTENT`, and with it the panel's layout, stays 256 points.
  - `placed` gives the rectangle the picture is drawn in, apart from `draw`, so that the
    covering and the half sample are tested without reading egui's shapes back. The half sample
    moves only the picture: the mark and the circle stay at the middle of the square.
  - `Source::water` is the water block's name and color, read from the world's registry by the
    id in the clamped definition, so there is none without a sea or with a water of air, and
    then the legend has no line for it. The key holds the color alone: a new name comes only
    with a new definition or a reload, which changes nothing in the picture.
  - The darkening is whole-number, `channel * (128 - min(depth, 64)) / 128`, on the sRGB bytes,
    as the slope's shade is for the land.
  - `depth` saturates at 255; it cannot be negative, `Ground::water` being above the ground.
  - A band's output is three bytes a sample: biome, shade, depth.
  - The tests' expected picture is worked out sample by sample from `Generator::ground`, with
    the slope and the darkening applied again, over a sea of level 2, below the flat ground of
    the test's biomes.
  - ARCHITECTURE.md is unchanged: no crate, contract or entry point changed, and it already
    names `biome_map.rs`.
  - Issue #60 is fixed whole here, so this step's commit can close it.

## 4. feat(sandbox): an ocean and beaches
- Status: done
- Changes: the texture and `CREDITS.md`; `sandbox-game` (`lib.rs`, `terrain.rs`, `biomes.rs`,
  `trees.rs`, `sounds.rs`, `echo.rs`, `saving.rs`); the launcher (the scene `coast`); README,
  CLAUDE.md (the scenes); ARCHITECTURE.md. The commit body has the desktop and web benchmarks
  before and after, and closes #60 if step 3 did not.
- Tests: ids of the old blocks unchanged, and the new one has a color, a texture, a sound and a
  place in the echo and can be saved as chosen; the parameters; at the start there is land under
  the camera, with sea, a beach and each kind of tree near; a player lands, and walks from the
  beach onto the water; `sandbox:sea` at 0 gives the definition of M21; a save of M21 opens, and
  its brick is there at 0; the scene linked and hosted.
- Decisions:
  - Water is the fourteenth block and the nineteenth texture, both declared after the others, so
    no id moves. Its color is the mean of its texture, (0.67, 0.90, 0.98), as for the others
    (it is also what the map paints the sea with). The texture is the pack's `water` tile saved
    without its alpha channel (all 255), 1 962 bytes.
  - Water's sounds and echo are sand's, which are dirt's: `sounds.rs` gives it dirt's material
    and `echo.rs` counts it soft.
  - At `sandbox:sea` 0 the game asks for `sea: None`, not a sea of share 0, so that the
    definition is literally M21's (the engine would make the same of both).
  - Coast (160), depth (30) and beach height (2) are constants in `terrain.rs`, named there as
    the plan's values.
  - `BIOMES_START`, where the camera starts but in the window, is at (600, 300, 500), looking at (549, 66, 162), north and down: sea to the
    north-west, a beach under the view, desert beyond, pines on a mountain to the west
    that comes down to the water. Chosen by pictures; it is 200 blocks south of the plan's
    point so that the sea, the mountain and the plains are all in the picture.
  - From qa: the window starts apart from that view, at `BIOMES_LANDING`, because the player
    landed under `BIOMES_START` looked level into a forest with no sea in sight. It is at
    (580.5, 340.5), on grass behind a beach (ground top 69), looking north-west at (455, 63, 241):
    the sea across the view, the mountain on the left. On the sand itself the sea was a thin band,
    so the higher grass was chosen, by pictures from eye height. The camera waits at y = 300, as
    high as `BIOMES_START`, above the highest ground. The scenes, the recorded flight and the
    flying start keep their views, and a save keeps its player.
  - The landing place is fixed, so the dry ground facing the sea holds only near the defaults.
    Measured in review, each value set before the first tick, always at that column: ground top
    68 on grass with `trees` 2 or `biome_size` 512; 69 with `sea` 0 or 0.2 (dry); 70 with seed 1;
    59 on grass with `sea_level` 0; 63 on sand with `sea_size` 512; on the water, which is solid,
    at 62 with `sea` 0.95 or `sea_size` 8192 and at 128 with `sea_level` 128. None fails to land
    or buries the player.
  - The landing's test works from the loaded blocks, after loading again around the ground (the
    area around the waiting camera reaches too little sideways): straight ahead and 20 degrees to
    each side, water within 100 blocks that goes on for 64 more, seen over all before it. 20,
    because the mountain takes the view beyond about 25 degrees on the left.
  - `FOREST` is at (840.5, 69.62, 700.5), looking at (830.5, 70.62, 700.5): the ground there is
    at y = 67, and the eyes are 1.62 above the feet.
  - `COAST` is at (545, 84, 390), looking at (560, 62, 331.6): 22 blocks above the sea, over the
    grass behind the beach, the sea to the left and the desert and plains to the right. A new
    `Opening::Coast` puts the camera there, and `Opening::Forest` shares its helper
    (`viewing_the_biomes`).
  - The tests that named places near the old start moved to places near the new one (each
    biome's surface, the trees' kinds, the forest's oak). The test of a save from before the
    trees sets `sandbox:sea` to 0, since the sea would cover its place.
  - The save of M21 is made by a test game, `BeforeSea`, as `BeforeTrees` is for M20: M21's
    thirteen blocks and sliders, with the biomes and trees declared by today's `biomes.rs` and
    `trees.rs`, which this milestone does not change.
  - ARCHITECTURE.md is unchanged: no crate, contract, layer or entry point changed.
