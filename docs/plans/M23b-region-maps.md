# Plan: M23b Region maps by games

Status: Approved
Base: f43f668842ba53c65fab88eef98f4b33e9c387d9
ADRs: 0059, 0060, 0061 (build on 0019, 0020, 0033, 0043, 0051, 0055 to 0058)
Implementer model: opus
Goal: a game writes region maps of its own, for its stages to read, and its stages may change the
ground, which those after them see.

You see:
`cargo run -p sandbox -- --world biomes`, or `?world=biomes` on the page: villages, each a flat
clearing of dirt with a few huts to walk into, and a dirt road from one to the next that goes round
the water and the steep slopes, with no tree standing on it. All of it is made by the game's
module. The slider `sandbox:villages` makes them fewer; at 0 the world of M23a is back, with what
was built in it. A world saved by M23a opens with the villages, and so as another terrain, as M23a
did with the islands. Agents screenshot the new scene `village` (a village from a little above, a
road leaving it), also with `--hosted`, and `biomes`, `forest`, `coast` and `islands`.

Done when:
- With no stage, every committed hash of a chunk is unchanged and `GENERATOR_VERSION` is still 1;
  with `sandbox:villages=0` the sandbox has the definition and the save record of M23a (tests).
- The `load` benchmarks of `hive-worldgen` stay within 5 % of `Base` (steps 2 and 3).
- `cargo bench -p hive --bench stages`, with the trench of step 4: `hosted-trench` at most 1.35
  times `none`, at 1 and at 4 threads (M23a's ball, which makes no map, took 1.24 and 1.19);
  `linked` and `hosted` within 5 % of `Base`.
- The same world with maps and shaped ground comes out with 1 and with 8 threads, in two orders of
  chunks, linked, hosted on wasmtime, and hosted inside a worker in Node (tests).
- `cargo run --release -p sandbox -- --benchmark --world biomes`, two runs each, alternated with
  `Base`, all with `sandbox:sea=0.2`: with `sandbox:villages=0` the 99th percentile of a frame's
  work and `loaded` are no worse than on `Base` beyond the spread of the runs; with the villages
  the 99th percentile is at most 1.0 ms and `loaded` at most 1.3 times that of `Base`.
- `node scripts/web-benchmark.mjs benchmark world=biomes`, three runs each, medians: with
  `set=sandbox:sea=0.2,sandbox:villages=0` no worse than `Base` beyond the spread; with the
  villages, `loaded` at most 1.5 times that.
- The scenes `terrain` and `mountains` are pixel by pixel those of `Base`; the reference images and
  the committed save pass unchanged. `scripts/check.sh` passes.
- Manual: the owner walks the road from one village to the next on desktop and in a browser, enters
  a hut, moves the slider to 0 and back, and changes `villages.rs` with the game open.

Out of scope:
- Water above the sea's level told as ground, rivers on the debug map: M22b.
- Maps that see what earlier stages did to the ground, and a stage that reads another stage's map:
  the first milestone that needs one (ADR 0059).
- Regions made once for all Web Workers: when a measurement asks for it (ADR 0059).
- Maps read in the tick, buildings from templates, who lives in the huts: "Mods and entities".
- Ground made over `Land::Empty`; the villages on the debug map, which shows the land alone.
- Bridges and roads over water: where a road would need one, there is no road.

Defaults taken without asking:
- The slider goes from 0 to 1, starts at 1 and is the chance that a cell that could have a village
  has one. The scenes of the world of biomes show the villages as the world does.
- Only blocks that exist are used: dirt for the road and the clearing, brick, wood and stone for
  huts.
- Time spent on maps is part of the metric `worldgen`, as that of stages is.
- Two open issues are taken where the plan rewrites or builds on their code: #63 in step 1, and the
  repeated body and ARCHITECTURE.md's length of #64 in steps 2 and 4. The rest of #64 stays open.

## Design

**`hive-worldgen`** (layer 2). A stage gains three things, none by default:

```rust
pub trait Stage: Send + Sync { // besides name and run
    fn map_side(&self) -> Option<u16> { None }     // chunks on a side of a region
    fn map(&self, region: &MapContext<'_>) -> Result<Vec<u8>, StageError>;
    fn shapes(&self) -> Option<u16> { None }       // the most blocks it moves a ground by
    fn shape(&self, column: &ShapeContext<'_>) -> Result<Option<Shape>, StageError>;
}
impl MapContext<'_> { position() -> [i64; 2], stage_seed(), ground(x, z) -> Option<Ground>, error(why) }
impl ShapeContext<'_> { position() -> [i64; 2], stage_seed(), given() -> ChunkGround, map(dx, dz), error(why) }
// StageContext and LandView gain the same, of the stage that runs:
fn map(&self, dx: i32, dz: i32) -> Result<Option<Arc<[u8]>>, StageError>;
```

`MapContext` and `ShapeContext` also give an owned value, as `StageContext::land` does, for what a
module's imports must own.

- A new `atlas.rs`. `Atlas` has the land's `Survey`, if any, the stages in order, the store of
  regions and the store of shapes. The generator, `StageContext` and `LandView` share one. The
  stages that lay the land keep the `Survey` alone, so nothing holds itself.
- *Both stores* hold cells that are filled once: the lock covers the look-up only, and who finds a
  cell being filled waits for it. An error fills it too. First in, first out, the newest staying
  whatever its size. Making a region reads the `Survey` alone and making a shape reads regions, so
  no two threads wait for each other.
- *Regions*, by stage and place: at most 64 MiB and 4096 of them.
- *Shapes*, by chunk column: what all shaping stages together made of it, or that none touched it;
  at most 2048 columns. A `Shape` says of each of the 1024 block columns that it was left, or its
  height and the top block named, if one was. A column left keeps the height and the top block that
  earlier stages gave; one set without a top block has the land's at its height, whatever an earlier
  stage named. The engine brings each height to within the stage's limit of the one it was given.
- *What a shape costs.* The ground given is worked out as it is read, as a `ChunkGround` is today.
  So a column that no stage touches costs a call and no noise, and one that is touched costs its
  1024 columns of noise, once more if it is later a chunk's own. None of them enters the land's
  store of 1024 columns but a chunk's own, as today. The trees, which ask as far as two chunk
  columns away, have each of those shaped, once. In the prototype the villages touch 3 % of the
  block columns.
- *The ground told* is the land's with the shape over it, in one place, for `chunk_ground`, `ground`
  and the land's stages, and `low` and `high` of a column follow it. The top block is the shape's,
  or the land's for that height. A beach stays one only within the beach's heights. `water` and the
  blocks of the sea follow from the height, as today. `Bounds` widen by the sum of the limits.
- Without a shaping stage no shape is looked for, and the code of today runs.
- Asking for the ground can now fail: `ground` and `chunk_ground` of a context, and the trees'
  stores, give a `Result`. `Generator::ground` stays the land alone, and its docs say so.
- Before a stage of the game runs, the chunk column's shape is there, and before it runs or shapes,
  the region of its map that holds the column. For a chunk of sky too: it is one look-up, since the
  chunks of a column share them, and the land and the trees still leave such a chunk at once. So a
  copy of a game's code is only called from inside another for what is farther away.
- `forget_columns` empties both stores too.

**`hive-api`** (the contract; ABI 6), `stage.rs`:

```rust
pub struct StageDef { /* name, version, values */ pub map: Option<u16>, pub ground: Option<u16> } // Default
pub trait Stages: Send + 'static { // besides copy, start and run
    fn map(&mut self, stage: StageId, region: &MapRegion<'_>) -> Vec<u8> { Vec::new() }
    fn shape(&mut self, stage: StageId, column: &mut ShapeColumn<'_>) {}
}
impl MapRegion<'_> {
    position() -> [i64; 2],   // in regions: its first chunk is position * side
    origin() -> [i64; 2],     // its first block column
    side() -> i64,            // in blocks
    ground(x, z) -> Option<Ground>, grounds(&Grid) -> Option<Vec<Ground>> // the land alone
}
pub struct Grid { pub x: i64, pub z: i64, pub step: u32, pub columns: u32, pub rows: u32 }
impl ShapeColumn<'_> {
    position() -> [i64; 2],                     // in chunks
    given(x: u8, z: u8) -> Ground,              // as earlier stages left it, not its own writes
    set(x: u8, z: u8, height: i64, surface: Option<BlockId>), // the last one counts
    map(dx: i32, dz: i32) -> Option<Vec<u8>>
}
impl StageChunk<'_> { map(dx: i32, dz: i32) -> Option<Vec<u8>> } // and what it has today
```

- `Setup::stage` refuses a side that is not a power of two up to 256 and a limit above 256
  (`SetupError::InvalidMap`, `InvalidGround`, with the stage's name). `stream` refuses nothing new.
- `map(dx, dz)` is the region `dx` and `dz` regions away from the one the chunk is in. `None` if the
  stage declared no map, or outside the world.
- `ground` and `chunk_ground` of a `StageChunk` now give the shaped ground, the stage's own shape
  and those of later stages included, since the land was laid on it. Their docs say so.
- A column never `set` is left as it was given, earlier stages' top block included. `None` in `set`
  is the land's own block at that height, and takes an earlier choice away. A height is brought into
  an `i32` by `set` itself, so that linked and hosted agree. `BlockId::AIR` may be a top block, as
  any declared one. Setting what was given is still a `set`.
- The docs of `ground`, `chunk_ground` and `map` say that `None` may also mean that another stage
  failed, whose error the engine then reports: a stage must not panic on it, which in a linked game
  would end the program first.
- `Grid` goes x fastest; positions beyond an `i64` stop at its end. `grounds` splits what is more
  than 4096 columns into several calls, and a grid of no column gives an empty list.
- More than 1 MiB for a region fails the stage.
- Neither the side nor the limit is in a save or compared at a reload: the stage's version speaks
  for both, and a stage that goes over to new code takes the new ones.
- **Wire.** `hive_map(StageId, position)`, whose whole reply is the region's bytes;
  `hive_shape(StageId, position)`, whose reply is a tag, 0 untouched or 1 and, for the 1024
  columns, a bit each that it was set, a bit each that it names a top block, the heights (`i32`)
  and the blocks (`u16`), with 0 in what a clear bit leaves out. New imports, each answered during
  the exports named and never in another: `stage_map` (a region and an offset; a tag, the whole
  length and at most 65 536 bytes from there) in `hive_stage` and `hive_shape`, `stage_land` (a
  grid of at most 4096 columns, each in the 12 bytes of `ChunkGround`) in `hive_map`, and
  `stage_given` in `hive_shape`. The engine checks a grid's size before it works.

**`hive`** (layer 4), `stages.rs`. `ListedStage` takes the side and the limit from the declaration,
also when `moved_to` new code, and the bytes of a job carry them (`SentStage`), since a worker
builds its generator, with its bounds and stores, before it has a copy of the module. The record
leaves them out. `GameStage` implements the three through the thread's copy, which is out of the
thread's list while it is called; so a call from inside another takes a second copy, which stays in
the list after. What a module's imports reach becomes one of a chunk, a region or a column. A stage
that fails inside another's question is the error of the chunk: the lent value keeps it, answers
`None`, and it wins over whatever the asking stage then did. Ids are checked in a shape as in
blocks. `streaming.rs` changes in one thing: a worker keeps its last two generators, not one, so
that chunks of two terrains that alternate do not throw the regions away.

**The sandbox**, new `villages.rs`: the stage `sandbox:villages`, version 1, value `amount`, map of
16 chunks (512 blocks, a *cell*), limit 16, `Place::BeforeTrees`. At 0 it is not listed. The numbers
are the prototype's (256 cells: 146 villages and 205 roads; a median of 4.7 ms a region), and the
implementer may tune them by pictures.

- *Village.* A cell tries 8 places at least 96 blocks from its border, drawn from the stage's seed
  and the cell. One serves if its biome is not the mountains and, over the 5×5 points 12 blocks
  apart around it, no ground is under water (`Ground::water`; the stage knows no sea level) and the
  heights differ by 10 at most. The flattest is taken, if a draw of the cell is below `amount`. Its
  height is the mean.
- *Roads.* A village is joined to that of the cell to the east and of the one to the south. The way
  is the cheapest (A*, integer costs, ties by index) over points 8 blocks apart within the two
  cells, one point from their outer border: 100 a straight step and 141 a diagonal one, and 60
  times the square of the climb in blocks. Points under water are closed. No road if the cost
  passes 51 200. Then, in this order: each point takes the height of the ground where it is; the
  points are smoothed sideways (three passes of 1-2-1); those now within 24 blocks of a village's
  middle take its height; and the heights of the others are smoothed (eight passes). A road steeper
  than 1 block a block between two points is not built. Both cells find the same road, so a
  region's map has its village and its up to four roads, and a chunk reads its own region alone.
- *Shape.* The clearing is round and flat to 24 blocks from the middle, and nothing else counts
  there. A road is the columns at most 2.5 blocks from its line, at the height of the nearest place
  of it, and comes to the ground over 4 more. Where several roads reach a column, it gets the mean
  of what each would give, weighed by what is left of its 6.5 blocks. Around the clearing its edge
  comes to the ground over 16 blocks; a road goes through that edge as it is, and the slope beside
  a road there is the mean of the two, each weighed by the fraction, 0 to 1, that is left of its
  own width: of 6.5 blocks for the road (of several, the sum) and of 16 for the edge. Clearing and
  road have dirt on top, on which no tree grows; what is beside them keeps the land's block. In the
  prototype no ground moved by more than 7 blocks, and 5 of 379,000 pairs of neighbouring columns
  of dirt differ by more than one.
- *Huts.* 4 to 6, 7×7, in some of 8 places evenly around the middle and 14 from it, all in the
  clearing, so that no road reaches one, with walls of brick or wood 4 high, a flat roof, a floor
  of stone and a doorway of 1×3 towards the middle. `run` writes them.
- A copy keeps the last regions it read, decoded. The game's `Stages` becomes one value with the
  islands and the villages, which goes by `StageId`.
- Villages near the start with these numbers: (721, 403), (836, 834), (277, 861). No hut or clearing
  may be on `BIOMES_LANDING`; if one is, the numbers change, not the landing.

Native and web run the same code. Region positions are `i64` and no y limit is assumed. **Main
risk:** a module's instance called from inside the import of another, which nothing does today. Step
1 tries it on wasmtime, in the page and in a worker. If it fails, the step stops and the owner
decides.

Dependencies: none.

## 1. fix(module): keep the address of a worker's instance valid
- Status: done
- Changes: `hive-module` (`worker.rs`, as #63 says: `Box::into_raw`, freed when a call was cut and
  in `Drop`), docs of `Imports` (an import may run another instance, never its own); closes #63.
- Tests: in the cases all three share, an import that makes another instance, calls it and answers
  with its reply; one whose inner instance traps, after which both the outer and a new one work; an
  inner call that grows the program's memory. By hand, the same in a browser.
- Decisions:
  - The main risk holds: an instance runs inside an import of another on wasmtime, on the page's
    thread and in a worker, the last two in Node and in a browser (Brave, Chromium 159, without a
    window, on a page made for it and not kept).
  - A type of its own, `Lent`, owns the address of `Box::into_raw` and frees it in `Drop`, and
    `WorkerInstance` has an `Option<Lent>`: all the ways out of `WorkerInstance::new` free it
    without code of their own, and the one `Box::from_raw` is next to its `SAFETY`.
  - `LEFT`, where the script leaves replies and texts, is a `Cell` and no longer a `RefCell`. This is
    not in #63; the browser found it. When the stack ends in `hive_module_leave` for an instance
    inside, the borrow was never given back, and the instance around it, which goes on, panicked on
    it ("RefCell already borrowed"). Without nesting nothing went on after that. Node did
    not show it, probably because its `TextDecoder` and `TextEncoder` are JavaScript and need more
    stack than that function, so that the stack ends in them first. So the gate does not guard it;
    the case fails in the browser with the `RefCell` and passes with the `Cell`.
  - A fourth case, which the plan does not name: a recursion without end through an import that runs
    an instance. It is the one way the two things a nested call shares, the stack and the
    `thread_local!`s, get in each other's way.
  - The instance inside is kept between calls, out of its place while it runs, as `GameStage` is to
    keep copies. One made at each level of that recursion filled the browser's room for memories
    ("Cannot allocate Wasm memory for new instance").
  - The first case nests three instances, the most the design has (a stage that asks for a shape
    that asks for a map).
  - The case of the memory has the inner reply as long as the whole memory of the program, so that
    it must grow, whatever its size is; on native it only checks the bytes.
  - The docs of `Imports` say what nesting costs in stack on native, measured with a test that was
    not kept: wasmtime gives each instance 512 KiB of its own.

## 2. feat(worldgen): maps of regions that stages read
- Status: done
- Changes: `atlas.rs`, `land.rs`, `generator.rs`, `stage.rs` (one body for the `ground` and
  `chunk_ground` of `StageContext` and `LandView`, of #64); ARCHITECTURE.md ("Where to start
  reading").
- Tests: hashes unchanged; 8 threads that read one region make it once; a region thrown away comes
  out again; both limits; an error reaches every chunk that needs the region and names the stage; a
  map sees the land of hills, biomes and a coast, and none over `Land::Empty`; regions at the
  world's ends. The commit body has the `load` benchmarks before and after.
- Decisions:
  - The `load` benchmarks, medians in ms, two runs of `Base` and two of this step:

    | `load/` | before | after |
    |---|---|---|
    | `hills` | 73.5, 73.4 | 72.5, 72.3 |
    | `biomes` | 166.5, 166.1 | 164.7, 164.3 |
    | `trees-none` | 172.7, 172.1 | 170.6, 170.8 |
    | `trees` | 193.5, 193.0 | 191.2, 191.0 |
    | `trees-many` | 339.9, 338.2 | 334.4, 334.5 |
    | `sea-none` | 176.0, 175.3 | 173.5, 172.8 |
    | `sea-inland` | 220.9, 219.9 | 219.1, 215.5 |
    | `sea-none-coast` | 177.7, 177.5 | 175.3, 175.1 |
    | `sea-coast` | 197.5, 196.8 | 199.5, 194.8 |

    No change beyond noise. A third run of `Base`, the last of all, is left out: from `biomes` on
    the same binary was 5 to 14 % slower than in the other two, so the machine was. The `before` is
    step 1, whose `hive-worldgen` is that of `Base`.
  - The one body of `ground`, `chunk_ground` and `map` (#64) is that of `LandView`. `StageContext`
    only borrows one and asks it. `generate` makes one view a chunk and moves it from stage to
    stage, so that it counts the `Arc` up once a chunk and not once a stage.
  - A `LandView` now holds the atlas, and so the stages, and no longer the land alone. Its docs say
    that a stage must not keep one, or it would hold itself.
  - The list of stages and its `Placed` moved from `generator.rs` to `atlas.rs`, with the side of
    the map read once, as the name is.
  - `Cells` in `atlas.rs` is a type apart from `Store` of `columns.rs`: a cell is there, and waited
    for, before its value is, and its bytes are counted when it is filled. `Store` lets two threads
    make one value, and the land's path stays as it was. `Cells` is generic over key and value, as
    the plan gives the shapes of step 3 the same store; it weighs values by `Store`'s `Weigh`.
  - A cell can be pushed out while it is filled. Who has it still gets its value, its bytes are then
    not counted, and a later question makes it again. It changes time alone, and takes 4096 newer
    regions, or 64 MiB, within the making of one.
  - A kept error counts as a cell and for no bytes. If the code of a map panics, the next one to ask
    tries again, and nobody waits forever.
  - The limit of 1 MiB for a region is checked in the atlas, though the plan names it under
    `hive-api`: it is one place for linked and hosted games, and without it the 64 MiB, which the
    newest region may pass, would bound nothing.
  - A side that is no power of two up to 256 panics in `Generator::with_game_stages`, as a bad name
    does: `Setup::stage` refuses a game's before (step 4).
  - The owned value of a `MapContext` is a type of its own, `MapLand`, with `ground` alone: a
    `LandView` has a chunk, whose column it keeps, and answers for the map.
  - A map works each column out by itself and does not look among the kept columns.
  - The region of the chunk is made in `generate`, before each stage that has a map, so a failed
    region fails all its chunks, also those whose stage would not have read it.
  - Tests are in `atlas/tests.rs`, through the generator save for three of `Cells` alone, whose
    cases need small limits or calls inside one another. The definitions of hills and coasts are
    those of `land/tests.rs`, now `pub(crate)`. The tests of the trees, which call their stage by
    hand, get their context from an atlas with a stage that does nothing in its place.

## 3. feat(worldgen): let stages shape the ground
- Status: done
- Changes: `atlas.rs`, `columns.rs`, `land.rs`, `terrain.rs`, `biomes.rs`, `trees.rs`, `stage.rs`;
  the crate's docs; callers in `hive`.
- Tests: over hills, inland, a coast and a sea, each block of a shaped world equals one written
  again in the test from the ground told, and the ground told is the same for a chunk's own column,
  a far one, a context and a `LandView`; a shape that touches nothing leaves every hash; two stages
  in order, where the second leaves a column the first paved, sets it with no top block, and sets
  another column of the same chunk; 8 threads shape a column once; no far column enters the land's
  store; the limit; a beach raised and land dug under the level; no tree on a top block it does
  not grow on, and a tree whole across the border of a shaped column; an error. Benchmarks as in 2.
- Decisions:
  - The `load` benchmarks, medians in ms, two runs of `Base` and two of this step, alternated:

    | `load/` | before | after |
    |---|---|---|
    | `hills` | 73.9, 73.7 | 74.5, 74.3 |
    | `biomes` | 166.1, 166.5 | 166.0, 165.9 |
    | `trees-none` | 172.2, 172.5 | 172.2, 172.1 |
    | `trees` | 192.0, 193.1 | 193.1, 193.1 |
    | `trees-many` | 337.2, 339.0 | 338.6, 338.7 |
    | `sea-none` | 175.1, 176.3 | 176.3, 176.1 |
    | `sea-inland` | 219.5, 220.5 | 220.9, 221.3 |
    | `sea-none-coast` | 176.8, 177.8 | 177.7, 177.7 |
    | `sea-coast` | 196.4, 197.2 | 197.0, 196.9 |

    All within 1 %. The first version had `hills` at 80 to 81 ms, 9 % slower, for three reasons that
    the code now avoids: the land was matched for each block column instead of once a chunk column,
    the look-up of a shape was inlined into `generate`, and the top block was worked out for columns
    that do not reach their surface in the chunk.
  - `Shape` holds, for each block column, `None` or a height (`i32`) and an optional top block, 8 KB
    in all, and not the bits and lists of the wire of step 5: the same data, simpler. It is in
    `land.rs`, next to the one function that lays it over the land, `Survey::shaped`.
  - `Shape::set` takes an `i64` and brings it into an `i32`, as the plan has it for `hive-api`.
  - The stages that lay the land keep the `Survey`, as the plan says, and ask their context for the
    shape only if the chunk's column is not kept: the kept one has the shape in it.
  - What a stage set lies over the land and not over the ground it was given: so a beach that one
    stage raises and the next puts back is a beach again. A column that was none never becomes one.
  - The soil under a top block that is named is the land's at that height. The plan names the top
    block alone; ADR 0060 says it.
  - The noise of a chunk column is worked out once for all the stages that shape it and for the limit,
    which read the same `ChunkGround`. For this its cells are behind an `Rc` and it is `Clone`, and so
    no longer `Send`; nothing sends one. The limit asks for the columns set alone, so one with few
    touched costs less than the 1024 the plan counts.
  - `generate` makes the shape of the chunk's column first of all, and not before the first stage of
    the game: the same where there is a stage that shapes, since that is the game's and runs for
    every chunk, and one place less to tell the stages apart.
  - The owned value of a `ShapeContext` is `ShapeLand`, with `given` and `map`, which the context
    borrows and asks, as `StageContext` does with `LandView`.
  - `Survey` is told the sum of the limits when it is built and widens its own `Bounds`, which the
    terrain, the biomes and the trees all take from it. For this `Generator` reads the game's stages
    before it builds the land's.
  - A limit above 256 panics in `Generator::with_game_stages`, as a bad side of a map does:
    `Setup::stage` refuses a game's before (step 4). A limit of 0 is allowed: top blocks alone.
  - `Store::get_or_make` takes a `make` that can fail and does not keep the error: the `Atlas` already
    does. Its one infallible use was in tests.
  - In `hive`, `LentChunk` expects that no ground fails, since no stage of a game shapes before step
    4, which is to keep the error as the plan says.
  - Tests are in `atlas/shape_tests.rs`, apart from those of the maps. The hashes with a stage that
    changes nothing are in `tests/determinism.rs`, with a third case the plan does not name: a stage
    that sets every column to what it was. Another moves a flat land, with and without trees, whole
    by 40 blocks, and by 80 with two stages, and compares it with the land made at that height: it
    fails without the wider `Bounds`, and, with two stages (from the review), if they are widened by
    the larger limit and not by the sum.
  - ARCHITECTURE.md changes in the one line that says where the ground and the maps are.

## 4. feat(api): let a linked game make maps and shape the ground
- Status: done
- Changes: `hive-api` (`stage.rs`, `setup.rs`, the wire of `StageDef`, ABI 6), `hive` (`stages.rs`,
  `convert.rs`); the fixture's stage `fixture:trench`: a map of 16 chunks over a grid of 64×64, and
  a trench 8 blocks wide and 6 deep across each region where the map says; ARCHITECTURE.md, contract
  6, whose text on stages gets shorter, so that the file ends below today's 3307 words (#64). A
  module that declares a map or a ground is refused at its start until step 5.
- Tests: each refusal of `Setup::stage`; the fixture's world with 1 and 8 threads and in two orders;
  a stage that asks for a far column and a far region, which others shape; one that fails inside
  another's question pauses the game with its own name; a reload-free change of a value makes new
  maps; the record of a stage with a map is that of one without.
- Decisions:
  - What a stage is handed is a thin type over a trait, as `StageChunk` is over `StageHost`:
    `MapRegion` over `MapHost` (`grounds`) and `ShapeColumn` over `ShapeHost` (`given`, `map`);
    `StageHost` gains `map`. Three traits and not one, so that what an export may ask for is in the
    types. `MapHost` has no question for one column: `MapRegion::ground` is a grid of one.
  - `ShapeHost::given` gives the whole chunk column, asked for at the first `given` and kept. So a
    linked stage that looks at one block column has 1024 worked out, as a hosted one will; one that
    looks at none has none.
  - `ShapeReply` is what a stage made of a column, `StageReply`'s counterpart: an iterator over the
    columns set. Its bytes are step 5's, as all the wire but that of `StageDef` is.
  - `Grid::positions` is public: the engine answers by it, and a game can pair it with the answer.
    Parts of a large grid are as many whole rows as fit in 4096 columns, or pieces of a row that
    does not. A grid of no column asks the engine nothing, and so is empty over `Land::Empty` too.
  - `Setup::stage` looks at the map before the ground, after all it looked at before. A limit of 0 is
    taken, as in step 3.
  - `StageDef` is `Default` as the plan has it, and the declarations there were end in
    `..StageDef::default()`.
  - `Remote`, the module's side, answers `map` with `None`, which is right for a stage without one:
    no module has one before step 5.
  - A module that declares a map or a ground is refused with `GameFault::Stage` and the stage's name,
    in `ModuleGame::start`, which a reload goes through too. No new variant, since step 5 removes it.
  - The side and the limit are already in the bytes of a job (`SentStage`), though step 5 names their
    test: `ListedStage` has the fields now, and a decoded one without them would be wrong without a
    sign. Tested with a hosted source whose declarations the test changes.
  - `CodeCopy::run` gives the chunk back also after a fault, and no longer inside the `Result`, since
    the error kept in it wins over a module's fault too.
  - The kept error is a type of its own, `Kept`, in `LentChunk` and `LentColumn`; the first one
    stays. `LentRegion` has none: nothing a map asks for can fail. A copy that was told `None` is
    not put back, as one that failed is not: it may have kept what it was told.
  - `ThreadCopy::take` takes the last copy put back, not the first. Of nested ones that is the
    outermost, so the copy that runs the chunks stays the same and finds what it kept.
  - The trench goes along x, in the row of the grid where the land is lowest; on flat land the
    stage's seed draws it. So the map needs the whole region. Its two bytes are the row and the
    depth, which is the stage's value: a changed value is seen only through a new map.
  - The fixture's options are `trench`, `trench_depth` and `trench_block`, like those of the ball.
    Its code of two stages is `Declared`, which goes by `StageId`; the ball now finds its own entry
    by it, and not the first.
  - The engine's tests are in `stages/tests/maps.rs`, apart from those of the blocks; the closure
    stages of `stages/tests.rs` gained two closures. Two tests the plan does not name: new code under
    the same version takes the side and the limit declared now, and the largest side and limit that
    `Setup` takes make a generator, which holds the limits of the two crates together.
  - ARCHITECTURE.md has 3294 words. What contract 6 lost (the copies each thread has,
    a module's copies, what a reload does) is in the docs of `hive` and of `stages.rs`.
  - The docs of `Stages` say that a thread may have three copies, and that what `map` or `shape`
    leaves in `self` may be missing in `run`: a game's author cannot see `stages.rs`, which alone
    said so (from the review).
  - The paragraph on stages in the docs of `hive` was wrapped again where it changed, one of the
    small items of #64; the others stay open.

## 5. feat(module): maps and shaped ground in hosted games
- Status: done
- Changes: `hive-api` (`wire.rs`, `dispatch.rs`, `remote.rs`, `guest.rs`, `module!`), `hive`
  (`module_game.rs`, `stages.rs`, `streaming.rs`), `benches/stages.rs`, the example `worker_cases`.
- Tests: the encodings, truncated ones included; the two stages of step 3 linked and hosted; a
  height beyond an `i32`; the side and the limit in a job's bytes, also after a reload; both sides
  joined; a region of 0 bytes, of 65 537 and of more than 1 MiB; a grid too large and an import
  called in the wrong export are faults; the fixture's world linked, on wasmtime and in a worker in
  Node is one; a reload with the same version makes the regions again and keeps an edited chunk;
  two terrains that alternate in a worker.
- Decisions:
  - `cargo bench -p hive --bench stages`, criterion's estimates in ms. `Base` and this step
    alternated, two runs each:

    | `view/` | `Base` | this step |
    |---|---|---|
    | `none/1` | 165.7, 164.6 | 164.4, 164.9 |
    | `none/4` | 51.1, 49.6 | 49.7, 49.1 |
    | `linked/1` | 187.6, 188.3 | 187.0, 187.3 |
    | `linked/4` | 56.1, 55.7 | 55.6, 55.5 |
    | `hosted/1` | 203.4, 203.5 | 203.3, 203.0 |
    | `hosted/4` | 60.0, 60.1 | 59.7, 59.8 |

    `linked` and `hosted` are within 1.1 % of `Base`, where 5 % was the limit. The trench, two runs,
    each against the `none` of its own run (163.4 and 164.4 ms on 1 thread, 49.8 and 49.5 on 4),
    where hosted may take 1.35 times as long:

    | `view/` | ms | times `none` |
    |---|---|---|
    | `linked-trench/1` | 180.1, 180.4 | 1.10, 1.10 |
    | `linked-trench/4` | 56.0, 56.1 | 1.12, 1.13 |
    | `hosted-trench/1` | 186.1, 186.6 | 1.14, 1.14 |
    | `hosted-trench/4` | 57.7, 57.9 | 1.16, 1.17 |

  - The benchmark has the trench linked too, which the plan does not ask for: it tells what the
    module costs from what shaping costs.
  - `StageHost::map` and `ShapeHost::map` changed from step 4: they give a `MapPart`, the length of
    the region and a piece of it, and `StageChunk` and `ShapeColumn` put the pieces together, as
    `MapRegion` does with the parts of a grid. So linked and hosted ask in the same way, and the
    engine copies a piece at a time and not a whole region for each piece.
  - `StageOp` has the three new imports and `dispatch_stage` takes a `StageWork`, the one of the three
    hosts that is at work. So which export answers which import is one `match`, tested in `hive-api`,
    and its refusals are `StageOpError`, which says what the import is for.
  - A grid of more than 4096 columns is a `WireError::BadValue`: a number that the request cannot
    hold. It is checked in `dispatch_stage`, before the host is called.
  - The number of bytes of a grid's ground and of a piece is not sent: who asked for the ground knows
    it, and `MapRegion` checks it; a piece shorter than the rest is followed by another question.
  - A shape that has anything but 0 where a clear bit leaves it out, or that names a block for a
    column that is not set, does not decode.
  - `hive_map` is given no side, as the plan has it: the module keeps the sides it declared
    (`SIDES` in `guest.rs`).
  - `i32` has an encoding now, for how many regions away one is.
  - ABI 6 stays: step 4 raised it for all of this, and nothing was released between.
  - `Lent` is the chunk, the region or the column that a module's imports reach. `CodeCopy::map` and
    `shape` take theirs by value, as `run` does, since the imports must own it; the column comes back
    with the error it kept, and the region does not, having none.
  - `decoded_generator` keeps the two used last, not the two made last. The price: after a reload a
    worker keeps the old module's generator and instances until another terrain takes their place.
    The test that held it to one, `decoded_jobs_of_one_definition_share_a_generator`, now holds it
    to two.
  - The fixture has new options: `trench_row`, for another map under the same version; `trench_bytes`,
    the size of a region, checked byte by byte; `trench_far`, with which three copies run one inside
    the other; and `pair`, the two stages of step 3, in `pair.rs`. Their heights beyond an `i32` have
    the low 32 bits of the height given, so that cutting one short would show.
  - `GameFault::Stage` is what a module that fails as it plans or shapes gives, and the refusal of
    step 4 is gone with its test.
  - The tests of threads and orders make the world linked and hosted in one function, with and without
    `trench_far`. One test the plan does not name: a module whose far region is too large and which
    then traps is reported with the region's error.
  - The two terrains that alternate are tested on native, through the bytes of their jobs and
    `decoded_generator`, which is all that a worker does with them; Node runs one terrain at a time.

## 6. feat(sandbox): villages and the roads between them
- Status: done
- Changes: `villages.rs`, `terrain.rs`, `lib.rs`, `islands.rs` (by `StageId`), the scene `village`
  (`sandbox`), README.md, the list of scenes in CLAUDE.md, ARCHITECTURE.md (`villages.rs` as the
  model of a map).
- Tests: the two cells of a road find the same one, over 64 cells; no road is under water; over the
  shaped ground of those cells, joins and crossings included, at most 1 in 10 000 pairs of
  neighbouring columns of dirt differ by more than a block; over a flat land made in the test, a
  cell gets a village at any height of it, and none where water covers it; a player walks from the
  village at (721, 403) to the next without jumping more than a block, and into a hut; no trunk on
  a road or clearing; the landing is as it was; with the slider at 0 the definition and the save of
  M23a, with its brick; the world linked and hosted. The commit body has the benchmarks of "Done
  when".
- Decisions:
  - `cargo run --release -p sandbox -- --benchmark --world biomes`, two runs each, alternated, all
    with `sandbox:sea=0.2`:

    | | `Base` | `villages=0` | villages |
    |---|---|---|---|
    | work, 99th percentile, ms | 0.69, 0.69 | 0.66, 0.67 | 0.68, 0.69 |
    | `loaded`, s | 1.19, 1.19 | 1.19, 1.19 | 1.19, 1.22 |
    | `worldgen`, ms a frame | 0.0265, 0.0268 | 0.0267, 0.0268 | 0.0301, 0.0304 |

    The limits with the villages are 1.0 ms and 1.3 times `loaded`. The villages add 13 % to
    `worldgen` and nothing to a frame that shows.
  - `node scripts/web-benchmark.mjs benchmark world=biomes`, three runs each, alternated, same sea,
    4 workers:

    | | `Base` | `villages=0` | villages |
    |---|---|---|---|
    | work, 99th percentile, ms | 2.9, 2.9, 2.8 | 2.9, 2.9, 2.8 | 3.0, 2.8, 2.7 |
    | page, 99th percentile, ms | 5.3, 5.2, 4.9 | 4.8, 5.3, 4.3 | 4.4, 5.4, 4.3 |
    | `loaded`, s | 0.35, 0.95, 0.99 | 0.96, 0.95, 0.97 | 0.98, 1.00, 1.04 |

    Medians of `loaded`: 0.95, 0.96 and 1.00 s, where 1.5 times that of `villages=0` was the limit.
    The 0.35 of the first run of all, on `Base`, was not seen again and is not explained. The longest
    `worldgen` of a frame goes from some 30 to some 77 ms, all in the workers.
  - `terrain` and `mountains` are byte for byte the files of `Base`, and so are `coast` and `islands`,
    whose views have no village, and `biomes` with `sandbox:villages=0`. `biomes` shows a village now.
    `forest` differs in 2467 of 921 600 pixels, in a strip far off between the trunks: no village or
    road can be made out in it.
  - The villages are not where the plan says: it names those of the prototype, whose draw it does not
    give. Those near the start are at (708, 366), (926, 846) and (326, 876), and the tests and the
    scene take these. Over the same 256 cells there are 152 villages where the prototype had 146. None
    reaches the landing, so no number was changed.
  - How a cell draws: numbers from `mix` over the stage's seed, a name and the cell. The first says
    whether the cell has a village, before any ground is asked for, and each pair after it a place; so
    the slider leaves villages out and moves none. Huts have draws of their own, by another name.
  - A road's points are in the middle of their 8×8 blocks and not at a corner, so that the outermost
    ones it may take are 12 blocks from the border on every side, more than a road's 6.5.
  - A road is always worked out from its western or northern cell, in numbers counted from there, and
    moved by whole cells after. Everything in it is exact in an `f64`, so the two are equal to the
    last bit; the region keeps `f64` for it, 24 bytes a point and some 10 KB for the largest
    region near the start. An `f32` would round the height of a road on a land far up or down.
  - A region has no village's bytes but its own: none for a cell without one, which has no roads. Its
    huts are drawn when it is read, from the cell alone.
  - Roofs are of the material the walls are not: wood over brick and brick over wood. The plan leaves
    it open, and in the pictures the huts stand out from the dirt this way. The door of a hut at a
    corner is in one of the two walls that face the middle, drawn.
  - A copy keeps 16 regions, what the largest view distance reaches, the oldest leaving first.
  - The code of both stages is `BiomeStages` in `terrain.rs`, beside the sliders and the ids that it
    goes by; the same type, over ids, is what the world keeps of their declarations. `Islands` and
    `Villages` have the methods of `Stages` as their own and no longer the trait, since neither is
    the game's whole code. The islands stay declared first, so their id is that of M23a.
  - The tests ask the engine for its shaped ground and for regions far away from inside the stage
    (`Asking` in `villages.rs`), in the first chunk it runs on: no interface of the engine gives them
    outside, and the chunks of 64 cells would be too many to load.
  - Over those 64 cells 7 of 408 337 pairs of neighbouring columns of dirt differ by more than a
    block, and no ground moved by more than 6. The player's walk is 597 blocks with 3 jumps. That the
    roads are dry and the huts' blocks are tested too; the slider, the ends of the world and the way
    round water have tests on lands made for them, which the plan does not name. From the review: so do
    the limits on uneven ground (a land that climbs 10 blocks over a survey, and one that climbs 11)
    and on steep roads (level points between villages 200 blocks apart in height), each seen to fail
    without its rule.
  - The test of saves from before a stage is now one for M22a and M23a, over an older game that takes
    its milestone; M23a's declares its stage written out, as the save has it.
  - The world linked and hosted is compared block by block from the first village to beyond the border
    of its cell, besides the picture of `village`.
  - ARCHITECTURE.md has 3305 words, below the 3307 of step 4.
