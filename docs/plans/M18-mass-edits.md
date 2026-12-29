# Plan: M18 Mass edits

Status: Approved
ADRs: 0045, 0046
Implementer model: sonnet
Base: 455a0cd
Goal: a game or mod changes a whole region with one small order through the Game API, and the result appears at once, without gaps.

You see:
In the terrain, on desktop and in a browser, B blows a crater with a burnt rim where you look,
as far as terrain is loaded (some 400 m at the default view distance), with a sound, and N fills
a ball with the chosen block. The slider `sandbox:blast` sets the radius of both, from 2 to 128.
The crater appears whole, goes on into terrain that had not loaded yet, and is there after a
restart. Agents check the new scene `blast`, also with `--hosted`, and `terrain` and `editing`,
which do not change.

Done when:
- `cargo bench -p hive-world`, on the development machine: `fill/ball_100` <= 5 ms,
  `fill/ball_128_over` (all but air) <= 10 ms (prototype: 3.3 and 9.2 ms).
  Both write air over rolling ground through the ball's middle, rock below and air above.
- `--benchmark blasts`, the recorded flight with an order of radius 100 every 2 s (step 5),
  medians of three runs: `work maximum` <= 12 ms, longest `mesh.swap` <= 50 ms.
- `node scripts/web-benchmark.mjs benchmark blasts`, medians of three: `work maximum`
  <= 16.7 ms, longest `mesh.swap` <= 250 ms. With `--slowed 4` the numbers are written down, with
  no target: a blast there is expected to take more than a frame.
  These targets are estimates: the prototype measured the writing and the meshing, not the
  frame that uploads a swap. If one is missed, the owner decides with the numbers.
- `--benchmark` without blasts: mean and 99th percentile of the frame time not above those of
  88126e9 by more than 5 %, medians of three runs of each, taken in turns.
- An order gives the same blocks before the terrain loads, half way and after: a test, over
  every shape and rule.
- No reference image changed. The quality gate passes.
- Manual: the owner blows craters near and at the edge of the view on desktop and in a
  browser, breaks blocks beside one, restarts and finds them; no gap is seen.

Out of scope:
- Other shapes, a bitmap, a mix of blocks: later variants (ADR 0045), when a game needs them.
- What an order changed, block by block, for drops: a later operation.
- Sound beyond 48 m, a fuse, debris: the phase "Mods and entities" and phase 3.
- Level of detail showing far edits: its own milestone.
- Orders over the network: phase 4.

Defaults taken without asking:
- A ball holds the blocks with `dx² + dy² + dz² <= r² + r`, in integers: `r²` alone leaves
  single blocks at the poles. Radius 0 is one block, 128 the largest.
- A box is any two opposite corners, both in it, and at most 257 blocks a side.
- `fill` gives `Ok(())`, not a count: what is owed cannot be counted yet.
- The size limit is a constant, not a setting: it is the API's contract.
- A world that does not stream is still meshed in place: it is small.
- Issues: none is worth taking first. The targets are on the frame's work, so #28 does not
  enter them.

Kept possible: several mods (orders add up in the order of the calls); structures that move
and dimensions (a shape is on the grid of the world it is given to); large scales (`i64`
corners and centres); a world without end (nothing assumes columns); recordings (an order is
data); bullets (many small edits in one tick become one swap).

## Design

**The Game API** (`hive-api`).

```rust
pub struct Fill { pub shape: Shape, pub block: BlockId, pub over: Over }
pub enum Shape { Box { from: WorldPos, to: WorldPos }, Ball { center: WorldPos, radius: u32 } }
pub enum Over { Any, Only(Vec<BlockId>), Except(Vec<BlockId>) }
pub enum FillError { UnknownBlock(BlockId), TooLarge }

impl World<'_> { pub fn fill(&mut self, fill: &Fill) -> Result<(), FillError>; }
```

`Host::fill`, `Op::Fill` (import `fill`, largest reply 4 bytes). `ABI` stays 1. Air is a block
like any other, in `block` and in `over`. A block of `over` that was not declared is refused
too. An empty `Only` changes nothing. Nothing is written on an error. The docs of `fill` say
that the first `stream` removes what was ordered before it, owed or not.

**Writing** (`hive-world`, new module `fill.rs`). An engine `Fill` of the same form, whose `over`
is a table by block id, so that each block costs one lookup. An id past its end, of a block that
a reload added after the order was given, counts as not listed.

- `Fill::chunks()`: the chunks the shape touches, in `ChunkPos` order; positions past the edge
  of `i64` do not exist.
- `Fill::apply(pos, &mut ChunkBlocks) -> bool`: for blocks not in a world.
- `World::fill(&Fill, chunks: &[ChunkPos]) -> Result<Vec<ChunkPos>, WorldError>`: writes the
  part in `chunks` as one change with one version, and gives those that changed.

A chunk of one block costs one lookup: spared, nothing changes; written and wholly inside, it
becomes the new id, with no array. So does any chunk wholly inside with `Any`. Others are
written a row of `x` at a time: the span of the shape in the row, by integer square root for a
ball. A chunk that changed is compacted. One emptied stays, as after `set_blocks`, so its
version tells the meshes. The borders stamped are those the box around the changed blocks
touches. A chunk that would not change is not copied, stamped or listed; air over a missing
chunk makes none.

**Owed chunks** (`hive`, `streaming.rs`, ADR 0045). `owed` maps (terrain, chunk) to its orders,
oldest first, with the definition, generator and revision they were given under, since the
request may change.

- *Order:* each chunk of the shape that is loaded is written and, if it changed, marked edited;
  each that is not goes to `owed` under the requested terrain.
- *Submit:* before the walk, the owed chunks with no job in flight for their position, at most
  128 at a time, half of `MAX_GENERATING`, so that the terrain around the player goes on
  arriving whatever is owed. One whose position has a job of another terrain waits for it.
- *Accept:* a result whose (terrain, chunk) is owed gets the orders and leaves `owed`. If its
  terrain is still the one requested and the chunk is wanted, it is stored as an edited, unsaved
  chunk, with `arrived` taken after, so jobs mesh it; if not, it goes into the `Save` and never
  into the world. One the orders did not change is as if never owed. Every result that had
  orders, stored or not, counts as 4 of a tick's 64 mixed chunks (about 80 µs against 21).
- Invariant: no chunk loaded with a terrain is owed an order in it.
- `finish` (for `finish_loading`) also empties `owed`. `Runner::finish_orders` submits and
  accepts until `owed` is empty, with no share of a tick; other results that come first are
  accepted as in any tick. `Saving` calls it before the save of `activity` and of `exit`, not
  before the periodic one. `chunks.waiting` counts the owed chunks too.
- `Save::set_chunk` takes `Option<&ChunkBlocks>`, and `Chunk::content` becomes public.

**Swaps** (`hive`, `client/chunks/streamed.rs` and a new `swap.rs` beside it, ADR 0046). A pass:

1. takes results; those of the swap, told by its number, are kept in it, outside the 3 MiB a
   frame takes of the others, and those of an older swap are dropped;
2. ends the swap if none is missing: every entry replaced in this pass, chunks the world no
   longer holds left out. `check` skips the chunks of the swap and those around a write that
   waits; those it met meanwhile are looked at again;
3. reads the writes, with those that waited. Around each written chunk are 7 it can put out of
   date. A write waits if one of its 7 is in the swap or among the 7 of a write that waits,
   repeated until nothing changes;
4. of the others, collects what `mesh_edit` would mesh today. At most 8: meshed now, as today.
   More: a swap of them all, or, with a swap running, these writes wait too. A write that waits
   does so until the swap ends: it holds back what overlaps it by step 3 and is not counted here
   again, so a small edit elsewhere is still drawn at once;
5. submits the swap's jobs, all of them, then the others, 64 in flight.

A chunk of air, like a buried one, needs no job: its empty mesh is ready at once, and in a swap
it too waits for the others. The swap has its own list of what is missing, apart from
`in_flight`; an ordinary job already in flight for one of its chunks is `overtaken`. It also
keeps the writes it came from: after a reload that changes no look they are read again, and its
chunks looked at again, since not all come from a write of that pass; this starts a new swap in
the same pass. A look at everything (a changed look or drawing, a log overrun) forgets the swap
and the writes that wait. `finish_streamed` goes on until no swap is left. `mesh.swap` is the
time from the pass that starts a swap to the one that ends it, recorded in the latter.

**The sandbox** (`editing.rs`). B gives two orders: a ball of the radius over all but air, of
a new block `sandbox:scorched` (dark burnt earth, declared last), then one of air, smaller by
`max(1, radius / 16)`. N gives one, unless the ball would reach the player. The sound
(`blast.wav`, from `make-sounds.mjs`) is played at most 30 m away, towards the blast, since
none is heard past 48. Neither key works while a flight plays, `blasts` apart.

Native and web run the same code. Contracts: 1 (`World::fill`) and 6 (`fill`) grow; none changes.

Dependencies: none new (`criterion`, already in the workspace, for a bench in `hive-world`).

## 1. feat(world): write a shape in one change
- Status: done
- Changes: `hive-world`: `fill.rs`, `World::fill`, `Chunk::content` public, a bench `fill`;
  ARCHITECTURE.md (contract 1).
- Tests: over seeded shapes and every `over`, the blocks are those a walk over every position
  gives, across chunk borders, at negative positions and at both ends of `i64`; one version for
  all, only the borders with a changed block stamped; `heap_bytes` stays the sum; a chunk
  held elsewhere is not copied when nothing changes; one covered whole takes no array.
- Decisions:
  - `Fill`, `Shape` and `Over` are public in `hive-world`, with the names of the Game API's,
    and the tables of `Over` are `Vec<bool>` indexed by `BlockId::index`: a lookup is one bounds
    check, and `hive` can build one from a list without a helper here.
  - `hive-world` has no size limit: the constant belongs to the Game API, which refuses the
    order (step 2). `Fill::chunks` lists every chunk, so whoever takes a shape from a game bounds
    it first, as the docs of `Shape` say. No `u32` radius or `i64` corner overflows.
  - The rows are written by `ChunkBlocks::write_rows` in `chunk.rs`, which takes the span of a
    row and the rule as closures, so that the array's layout stays private to it (contract 1);
    `fill.rs` has the geometry alone.
  - `ChunkBlocks::rows_would_change` reads up to the first block that would change before
    `World::fill` calls `Arc::make_mut`: a chunk held elsewhere is not copied for nothing, at the
    cost of reading the rows before that block twice.
  - A chunk someone else holds that is to become one block is copied and then replaced, not made
    anew: it is rare (a job holds it), and a second path for it was not worth it.
  - The box around the changed blocks (`ChangedBox`) is what `write_rows` gives and
    `Chunk::stamp_changed` takes; the borders it reaches are exactly those with a changed block,
    as `set_blocks` stamps them.
  - A position given twice to `World::fill` is listed once, since the second write changes
    nothing; one the shape does not touch is skipped. A chunk whose blocks do not change keeps its
    form, array or one id: only a changed chunk is compacted.
  - The bench's ground is `10 sin(x / 37) + 8 cos(z / 23)` around y = 0, the ball's middle at
    (5, 0, 11), off the chunks' corners; `ball_100` is over any block and `ball_128_over` over
    `Except(air)`. Each iteration has a new world, built and dropped outside the time. Measured
    here: 3.6 ms and 7.1 ms (targets 5 and 10).
  - The tests compare with a walk over every position of the chunks around each shape, one past
    its box on every side, with their own membership rule in `i128`; the seeds are a fixed
    `xorshift64`, so no dependency.

## 2. feat(api): give orders from games
- Status: done
- Changes: `hive-api` (`world.rs`, `wire.rs`, `dispatch.rs`, `remote.rs`, `guest.rs`),
  `convert.rs` and `Host` in `hive`, over the loaded chunks alone, as the docs of `fill` say
  until step 3; ARCHITECTURE.md (contract 6).
- Tests: the encoding both ways, truncated and wrong bytes; an unknown block and a shape too
  large write nothing; a hosted game and a linked one give the same world; the module of the
  tests that lacks the import still runs.
- Decisions:
  - The limit is one public constant of `hive-api`, `MAX_FILL_RADIUS` = 128, and a box side
    is at most `2 * 128 + 1` = 257: the two limits of the plan are one. Like `MAX_STREAM_RADIUS`,
    `hive` does not re-export it.
  - `engine_fill` (`convert.rs`) does all the checks: the block to write, then the list of
    `over`, then the size. An order wrong in both gives `UnknownBlock`, as the other operations
    check ids first. Its `over` table has the registry's length.
  - `Op::Fill` is the last of `Op::ALL`, so the numbers of the others stay. On the wire, `Shape`
    is tag 0 (box) or 1 (ball), `Over` 0 (any), 1 (only) or 2 (except), and `FillError` 0
    (unknown block) or 1 (too large); `Fill` is its fields in order.
  - `WorldState::fill` gives `World::fill` the chunks of the shape that are loaded, and marks
    edited those it returns: a chunk the order does not change is not saved, unlike a chunk of a
    `set_blocks` batch, as the plan's "if it changed" says.
  - "The module of the tests that lacks the import" is read as a module in the text format,
    which imports what it names alone: the fixture is built from this `hive-api` and so imports
    `fill`. The test says it by name.
  - The fixture has a new option `fill` (off by default, so the benchmarks that use it do not
    change): each tick an order around the block it writes, and two refused, which it counts.
    The hosted and linked games are compared block by block with it.
  - The order's tests over a stream are in `streaming.rs`, whose fixture moves the area and
    loads it; those of the rules and limits are in `world.rs`, without a stream.

## 3. feat(hive): complete orders where the world is not loaded
- Status: done
- Changes: `streaming.rs`, `world.rs`, `runner.rs` (`finish_orders`), `client/saving.rs`;
  `Save::set_chunk`; the docs of `fill`; ARCHITECTURE.md.
- Tests: the same blocks with the order given before, during and after loading, and with a
  chunk's job in flight; orders overlap in the order given; a chunk edited, saved and unloaded
  gets the order over its edit; a definition changed while chunks are owed leaves the edit with
  the old terrain and stores none of its chunks, also when a third one still shows; with 729
  chunks owed, wanted ones still arrive; an order kept over a reload that adds blocks; an order
  wholly out of reach is in the save and loads nothing; `finish_orders`, `save` and `open` give
  all of it, and `save` alone what is done; the window completes orders before a last save and
  not before a periodic one; the invariant above, over seeded moves and orders.
- Decisions:
  - `Save::set_chunk` taking `ChunkBlocks` needs `ChunkBlocks::uniform` public in `hive-world`,
    which the plan does not list. The tests and the bench of `hive-persistence` pass
    `Chunk::content`.
  - An `Owed` keeps the definition, generator and revision of the latest order given in its
    terrain: the same terrain may have been asked for again, under a new revision.
  - The orders are `Arc<hive_world::Fill>`, one for all the chunks of an order: a box has up to
    729 and `Over` holds tables.
  - `owed_generating`, the positions whose job the owed pass submitted, holds the limit of 128
    (`MAX_OWED_GENERATING`). A job the walk submitted for a chunk that is owed does not count:
    its result gets the orders all the same.
  - `OWED_COST` = 4 is a constant beside `MIXED_CHUNKS_PER_TICK`, and `accept` returns what a
    result counts instead of whether it stored a mixed chunk.
  - A result whose orders changed it, wanted and of the requested terrain, is stored by `store`
    and put in `unsaved` without `mark_edited`, so it has no entry in the log of writes: the
    version it arrived at covers the orders.
  - `WorldState::fill` owes after `World::fill` succeeded, so a refused order owes nothing.
    An order that can change nothing, as an empty `Only`, is not told apart: far chunks are
    generated for it and dropped as never owed.
  - `waiting()` itself counts the owed chunks, so the gauge and the map's readers need no
    second number. The tests of the window use it to see what is owed.
  - The window completes orders only with a save to write them to: a game that runs unsaved
    does not wait. `Runner::finish_orders` also runs for a game paused by a fault, which is
    harmless and not worth a condition.
  - The test "also when a third one still shows" makes the third terrain's job be in flight
    when the order is given, so that its chunk arrives under an older revision than the owed
    one: without the rule, `newer` would store the owed result over it.
  - The step 2 test of an order over a stream now expects the far chunk to get the order, and
    was renamed.
  - (From the whole review.) An owed result that its orders did not change is stored only if
    its terrain is still the requested one, not also if `newer`: the owed pass submits jobs for
    terrains no longer requested, and with nothing loaded there `store` took them for newer, so
    old terrain showed in the new world and took the orders given while it did. It also drops
    the unchanged result of a walk job that was in flight when the definition changed, which
    would have shown for a while: the walk starts over and asks again. It narrows the plan's
    "as if never owed".

## 4. feat(sandbox): blow craters and fill balls
- Status: done
- Changes: `sandbox-game` (`editing.rs`, `sounds.rs`, `lib.rs`, `saving.rs` if the new block
  needs it), `blast.wav`, the scene and opening `blast`: from the view of `terrain`, a crater of
  radius 40 on the hills ahead and a ball of brick of radius 12 beside it, both ordered on the
  first tick, after the game's `stream`, so that all of it is owed (the implementer picks the
  places by looking, and writes them under Decisions); README and CLAUDE.md's list of scenes.
- Tests: B and N change what they say at every radius; N spares the player; neither acts while
  a flight plays; an old save opens with the new block declared.
- Decisions:
  - `sandbox:blast` starts at 16 (the plan gives the range alone): a crater 33 blocks across,
    large for a first press and far from the slowest one. It is rounded to whole blocks.
  - The actions are `sandbox:blow` (B) and `sandbox:ball` (N), so that neither has the name of
    the slider. Both act on the press alone, not repeated while held.
  - B and N aim with a ray of 1024 blocks, the longest the engine casts, which ends where the
    world is not loaded. Both put the middle of their ball on the targeted block, not before it.
  - N writes over any block (`Over::Any`), as the air of a crater does. B alone sounds: the
    plan's "with a sound" is said of B.
  - "The ball would reach the player" is: it holds a cell the body overlaps while walking, else
    the camera's cell, the same two cases as placing a block; a body left behind while flying
    does not count. The test is the nearest cell of that box, by the engine's `r² + r`.
  - The scorched block is a dirt to the ears: it shares dirt's steps and breaking (no new
    files) and counts as soft for the echo, or a walk in a crater would be silent.
  - It is saved by name as the chosen block (`saving.rs`), since the middle button can copy it
    and no key chooses it; the version of the bytes stays 1.
  - It has a texture, `scorched.png`, instead of the plan's "dark, no texture": the owner tried
    the sandbox, took the nearly black block for a defect and asked for one. Like the others it
    is a 16x16 RGB PNG drawn by a seeded script that is not committed: wide patches of three
    ashen browns, flecks of ash and three short cracks of char, repeating without a seam. Its
    mean luma is some 40 % under dirt's. The color with textures off is its mean, sRGB
    (0.26, 0.20, 0.17).
  - `blast.wav` is 0.7 s, the longest that stays under 64 KB at 44.1 kHz (ADR 0017): a 55 Hz
    thud, a low rumble and 14 grains of rubble. The other files are written byte for byte as
    before. The sound is declared by `Editing`, after the sounds of the blocks.
  - The scene's places: the crater of radius 40 around (-30, 70, 20) and the ball of radius 12
    around (34, 72, 30), chosen by looking at the picture. The scene is the opening `blast`,
    a flag of `TerrainWorld`
    taken by the first tick of `edit`, after the `stream`; its crater also asks for
    the sound, which a screenshot does not play.
  - The radii are tested through the functions that build the orders, `crater` and `ball`, given
    by a small game over lines of blocks at every radius of the slider; B and N themselves, the
    slider, the reach and the sound through the sandbox at a few radii.
  - `player::cells` became visible to `editing.rs`.

## 5. feat(sandbox): benchmark a flight with blasts
- Status: done
- Changes: `--benchmark blasts`, the page's `blasts` and the script's word; an option of the
  game that gives one order, a ball of air of radius 100 over all but air, every 2 s of the
  flight, the first 2 s after it starts moving. Its middle is 64 blocks ahead of the camera on
  the level, at y = 64, the middle of the hills, so that it depends on nothing loaded. The report
  gains the longest time of each timing and in how many frames it was recorded
  (`client/benchmark.rs`); README.
- Tests: the arguments; the longest times and their counts; the blasts fall on the same ticks
  and places in every run; without the word nothing changes. The commit body has the numbers
  before step 6, in the three cases of "Done when" (desktop, page, slowed page).
- Decisions:
  - The orders are in a module of the game, `blasts.rs`, apart from B and N: they come from the
    flight, not from a button. The option is `blasts`, on with the text `on` alone, as the other
    options ignore a text that names nothing. The launcher writes the word and `on` itself, as
    the page does with `octaves`: the page does not link the game.
  - `Pilot::benchmarked` gives the ticks the benchmark's flight has moved, from the tick after
    the hold, only while the flight lasts. So F in the window gives no order, and the 60 s of
    the recorded flight have 29 (the 30th would fall at its end). The page's default 10 s have
    4, the script's word changing nothing else.
  - An order is given after the tick's edits, so after its `stream`, from the pose of that
    tick. It has no sound.
  - On desktop `blasts` stands where `vertical` does (`--benchmark [vertical | blasts]`), an
    enum `Route` in the place of the flag `vertical`; the report's first line is
    `flight: blasts`.
  - The report has the longest times in a new field, `BenchmarkReport::longest` (`LongestTime`:
    name, time, frames), and a section of its own after the averages, so that the lines of
    before read as they did. The GPU's times are not in it: none was asked, and they arrive
    late.
  - The tests take the orders from `Sandbox::flight_blast`, which `tick` itself asks, over the
    whole flight without loading the terrain; one more loads it and reads the hole.
  - Before step 6, on the development machine (RTX 3060, 1920x1080, nothing else running),
    medians of three runs. `mesh.swap` does not exist yet, so the longest `mesh` stands beside
    the work: the meshes of a blast are still taken in shares (ADR 0044).
    Desktop, `--benchmark blasts`: `work maximum` 7.95 ms, longest `mesh` 5.56 ms.
    Page, `benchmark blasts`: `work maximum` 13.6 ms, longest `mesh` 7.2 ms.
    Page, `--slowed 4`: `work maximum` 50.2 ms, longest `mesh` 4.6 ms.
    The longest `sim`, which holds the writing of an order: 5.08, 11.2 and 38.6 ms.

## 6. perf(hive): show a large edit in one frame
- Status: done
- Changes: `client/chunks/streamed.rs`, `swap.rs`, `client/panel.rs` (`mesh.swap`);
  ARCHITECTURE.md.
- Tests: after every pass, from an order to its end, the meshes drawn are all those of the world
  before or all those after; 8 chunks are drawn by the next frame and 9 by a swap; single blocks
  in 9 chunks make one; an edit inside or beside a swap waits, also when a neighbour streams in
  meanwhile; a small one far away does not, also while a large one far away waits; that large
  one does, with no gap; a reload with the same looks during a swap ends it, and what waited is
  drawn; orders on every tick end swap after swap; a chunk of the swap that unloads, a changed
  drawing and a reload leave no old mesh; a neighbour that streams in meanwhile is right after
  the end; a fill that buries chunks shows no gap. The commit body has step 5's numbers and the
  new ones.
- Decisions:
  - `swap.rs` holds `Swaps` (the swap, the writes that wait, the chunks held and those passed
    over) and the three parts of the pass that are about swaps (`end_swap`, `take_edits`,
    `draw_edits`), as a sibling of `streamed.rs`, whose items it uses became `pub(super)`.
    `mesh_edits` and `mesh_edit` are gone; `changed_by_writes` is the predicate they had, now
    also asked by `check`.
  - A buried chunk that a write changed is listed instead of getting its empty mesh in the
    recheck, so that it changes with the others. It does not count towards the 8, as before;
    a chunk of air does, as before. Air and buried have no job in a swap only: a chunk that
    streaming brings is meshed as before. A swap with no job at all (9 chunks emptied, their
    borders unchanged) is drawn in the pass that finds it, and records no `mesh.swap`.
  - The writes a swap or a waiting edit "came from" are worked out from the chunks collected
    (the sources whose version the chunk's entry lacks), not from the entries of the log:
    a listed chunk that was surrounded only later has no write in that pass. Writes are chunk
    positions.
  - A chunk that becomes held is taken off the list, whether its write waits for overlapping
    (after `admit`) or for making more than 8 (`draw_edits`), so that neither the frame nor a
    job draws the waiting write; it goes to those passed over. From the review: at first only
    the second did.
  - A job in flight for a chunk held by an overlapping write is kept: writes are read before
    jobs are submitted, so it shows the world from before. For more than 8 it is dropped, since
    a write whose chunk was surrounded only now was read before, and the job may show it (from
    the review).
  - A write waits if any of the 7 chunks around it is held, whether or not it puts that one out
    of date, as the plan's Design says; ADR 0046 speaks of a shared out-of-date chunk. The
    wider rule needs no look at the blocks and can only delay an edit, never show a half.
  - The swap keeps the registry number of its snapshots, and the pass that finds another one
    drops it: that is how a reload with the same looks is seen. A changed look or drawing
    forgets it in `look_at_everything`, a log overrun in `refresh`.
  - `jobs.in_flight` includes the swap's missing results, or the benchmark would take a world
    with a swap under way as loaded. The results of a dropped swap are not counted.
  - `mesh.chunks` counts every chunk a swap replaces, air and buried included.
  - The step 2 test of the nearest 8 of a large edit became the test of 8 against 9. The new
    tests are in `swap.rs` and use the fixture of `streamed.rs`, made visible to them; they
    run one job between passes, so that each state on screen is looked at.
  - On the development machine (RTX 3060, 1920x1080, nothing else running), medians of three
    runs, `work maximum` and longest `mesh.swap`.
    Desktop, `--benchmark blasts`: 7.96 ms and 1.87 ms (before: 7.95 ms; target 12 and 50).
    Page, `benchmark blasts`: 15.4 ms and 14.0 ms (before: 13.6 ms; target 16.7 and 250).
    Page, `--slowed 4`: 55.7 ms and 32.8 ms (before: 50.2 ms; no target).
    The longest `mesh`: 10.07, 12.8 and 5.6 ms (before 5.56, 7.2 and 4.6: the jobs of a swap
    are now taken together). The longest `sim`: 5.07, 11.5 and 38.9 ms. The page's slowest
    frames also hold `jobs` (2.3 ms, 9.8 ms slowed), which sends the workers their jobs: all
    of a swap's at once.
