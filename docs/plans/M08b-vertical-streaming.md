# Plan: M8b Vertical streaming

Status: Approved
ADRs: 0024, 0025
Implementer model: sonnet
Base: 5050c17
Goal: chunks load and unload around the centre in y too, with no limit on height or depth, and block coordinates become `i64`.

You see:
- `cargo run --release -p sandbox`: fly down through the ground and up into the
  sky with no end. The amplitude and wavelength sliders now make mountains more
  than 200 m from valley to peak. Breaking blocks underground digs into solid
  rock at any depth.
- The debug map has two views, from above and from the side, so the chunks above
  and below show their state.
- Scenes for the agents: `terrain`, `streaming` (both views of the map), and the
  new `mountains`.

Done when:
- The gate passes, with the committed hashes of generated chunks unchanged.
- An edit made at y = −5000 and one at y = 5000 are still there after flying 40
  chunks away and back (test).
- With the sandbox's default terrain, centre at y = 64 and radius 12, at most
  1100 loaded chunks are stored as 64 KiB, also after the definition changes and
  changes back (test in `hive`, with the sandbox's defaults copied; 988 in the
  prototype).
- `--benchmark` (the recorded flight), release, 1080p, three runs on the
  development machine: mean at most 1.5 ms and 99th percentile at most 2.5 ms
  (M8: 1.25 and 1.86), no frame over 16.7 ms in at least two of the three.
- `--benchmark vertical`, three runs: no frame over 16.7 ms in at least two.
- `i64` (step 1 alone, before and after, two runs each): `cargo bench` of
  `hive-physics`, `hive-worldgen` and `hive-mesh` within 10%.
- Manual, by the owner: fly down and up on desktop and in a browser, dig
  underground, and drag the amplitude to its maximum.

Out of scope:
- Caves and other things to see underground: a later stage of worldgen, after
  palette compression (phase 2), since they make most chunks mixed.
- Positions beyond `f32` precision, drawing relative to the camera: the ADR
  that ADR 0010 announces. Sunlight: phase 3 (ADR 0025).
- Several centres (portals, players): the first milestone that needs them.
- A limit on kept edits: M11.

Defaults taken without asking:
- The default sliders do not change, so that the recorded flight stays
  comparable with M8. Amplitude goes up to 512 blocks and wavelength to 2048.
- Camera speed stays at 25 m/s; there is still no collision (M9).
- In a streamed world, chunks with nothing to draw get no chunk border lines.
- The vertical flight is computed in code, not recorded: 30 Hz, from (0, 140,
  200) down to y = −400 and up to 600 at 40 m/s, drifting east at 5 m/s, yaw 0
  and pitch −0.3 throughout (38.5 s).
- The scene `mountains` looks from (0, 60, 128) at (−160, 40, −160), seed 7: the
  ground under the camera is near −100 and the heights in view run from about
  −100 to 130 (measured).
- Memory freed when `ChunkBlocks::fill` goes back to one id is not kept for
  reuse: a generation job makes a new `ChunkBlocks` anyway.
- `hive-world`'s `ColumnPos` is removed, as nothing uses it any more.

## Design

**Coordinates** (`hive-world`, ADR 0024). `WorldPos`, `ChunkPos` and
`SceneChunk::origin` become `i64`. Traps: `noise` adds 1 to a cell that may have
saturated at `i64::MAX` (use `wrapping_add`); `Walk::new` refuses an origin
outside the `i64` range, comparing in `f64` with a strict upper bound, since
`i64::MAX as f64` is 2^63; `within` compares axes before squaring.

**Single-block chunks** (`hive-world`). `ChunkBlocks` holds either one id or the
flat array. `new` and `fill` give the first form; `set` of a different id
expands it. New public methods: `ChunkBlocks::compact(&mut self)`, which goes
back to one id if all are equal, called at the end of `Generator::generate`; and
`Chunk::uniform(&self) -> Option<BlockId>`, `Some` only in the compact form.
Equality compares blocks, not forms. Writes by position never compact.
Copying whole blocks over a chunk (`replace_chunk`) takes the source's form, so
regenerated rock gives its 64 KiB back. The docs that promise a kept allocation
change.

**Meshing** (`hive-mesh`). `ChunkView::is_buried(&self) -> bool`: the chunk and
its six neighbours are each `uniform` and opaque, so no face can show.
`CullingMesher` returns at once for it and for uniform air, and for another
uniform opaque chunk visits only the blocks on its borders, in the same order as
today, so the output is identical. A buried chunk costs 0.40 ms today, and 4100
of the 5900 non-air chunks in view have an empty mesh.

**Streaming** (`hive`, `streaming.rs`). `StreamArea { center: WorldPos, radius:
u32 }`; `StreamError::TooManyChunks` becomes `RadiusTooLarge` (above 16). The
loaded set, the kept edits and the jobs are keyed by `ChunkPos`; a job makes one
chunk. A tick takes results until 64 mixed chunks are stored (about 21 µs each);
single-block ones are free and do not count. At most 256 jobs are in flight, so
the 9200 chunks of radius 12 load in at least 36 ticks on native, about as
today's columns do. On the web the pace is set by the 4 ms of jobs a frame: with
the default sliders about 2000 chunks need the noise, as today (taller mountains
need it for more), and up to 256 of them can be queued ahead of a mesh. This
closes issue 20.

**What changed** (`hive`, internal). Today the cache scans every chunk when the
world changes: 1.4 ms for 5900 chunks with 7 lookups each, and it needs 14, so
about 11 ms for 24 000 (radius 16, underground), up to 30 times a second.
Instead `Streaming` keeps a log of the chunks that arrived, left or were
written, each entry with a growing number, limited to the last 8192.
`changes_since(n)` gives the entries after `n`, or `None` if some were dropped,
and then the cache scans everything. The cache keeps its own `n`, so any number
of ticks a frame is fine and nobody clears the log (the objection of ADR 0023 to
a list of edits). A batch of writes adds one entry a chunk, however many blocks
it has. The first request, which empties the world, resets the log, so the cache
scans everything.

The cache rechecks each changed chunk and its six neighbours: it takes them all
out of `pending`, puts back those that are out of date and still have their six
neighbours loaded, and drops the entry of every one the world no longer holds,
which includes a loaded chunk regenerated as air. `pending` stays a `Vec` sorted
by distance, sorted once in a frame that rechecked something or moved the
centre.

A chunk is meshed once its six neighbours are loaded; one past the edge of the
world counts as loaded. A buried one gets its empty mesh during the recheck: it
never enters `pending`, takes no job and none of the 64 places, has no limit a
frame (a check is a few lookups, and at most 256 chunks arrive a tick) and does
not count in `mesh.chunks`. `scene_chunks` leaves out empty meshes in a streamed
world. ADR 0023's rules for edits do not change: `arrived` is now per chunk.

**Map** (`client/map.rs`). Two grids through the centre's chunk: from above (x
and z) and from the side (x and y, seen from the south, up is up), a square of 4
points every 5 with an edit dot of radius 1, one above the other. A new state,
*nothing to draw*, makes the ground's profile visible from the side: a loaded
chunk that the world does not hold (air) or whose mesh in the cache is empty.
One the world holds with no entry in the cache is *not meshed*; any other loaded
one is *drawn*. Only the cells shown are looked up, and the time counts in the
metric `ui`; the window fits its content (issue 21).

Web: the same code; jobs run in `run_pending` (4 ms a frame) as now.

Dependencies: none.

## 1. feat(world): use i64 for block and chunk coordinates
- Status: done
- Changes: `hive-world`, `hive-worldgen`, `hive-physics`, `hive-mesh`,
  `hive-render` (`SceneChunk::origin`), `hive`, sandbox; ARCHITECTURE.md
  "Coordinates". Benchmark numbers before and after in the commit body.
- Tests: conversions at `i64::MIN` and `MAX`; hashes unchanged, natively and in
  WebAssembly; new hashed cases beyond `i32`; generating at the last chunk of
  each axis does not panic; a ray across `i32::MAX` and one refused beyond 2^63.
- Decisions:
  - `CHUNK_SIZE` stays `i32`, as do local coordinates, face normals and the
    offsets between columns (`offsets`, `ColumnStatus::offset`); they are
    widened with `i64::from` where they meet a coordinate. The mask of
    `coords.rs` is `i64`, as what it masks. `ColumnPos` and `StreamArea::layers`
    are `i64` too, although step 4 removes them: they hold chunk coordinates.
  - A ray that starts on a plane takes 1 as the distance to the next one of
    that axis, instead of `floor + 1.0 - origin`, which is 0 beyond 2^53 (the
    plan does not mention it). Every origin beyond 2^23 is on a plane, being an
    `f32`; below, the computation and its bits are as before.
  - The bounds of a ray's origin are two `f64` constants, −2^63 (included) and
    2^63 (excluded).
  - The terrain stage computes a chunk's top as `bottom + (CHUNK_SIZE - 1)`:
    `bottom + CHUNK_SIZE - 1` overflows in the last chunk of the world.
  - `Request::within` compares each axis with the reach before squaring. The
    sort of the pending meshes (`Streamed::list`) squares in `i128` instead,
    since the world may still hold columns far from a centre that has just
    jumped and every one needs a key.
  - The check of the request's size stays in `u128`: its largest product is now
    near 2^125, which still fits.
  - `neighbour_pos` in `hive-mesh` adds without `checked_add`: a chunk
    coordinate is within 2^58, and `ChunkPos::new` refuses one past the edge.
  - Committed hashes: the cases that used `ChunkPos::MIN` and `MAX` keep their
    positions, now written `I32_MIN` and `I32_MAX`, and their hashes; five are
    new (two surfaces at 2^35 and 2^50 blocks, where `f64` is exact; the finest
    noise, the sky and the rock at the ends of the world, where the noise's
    cells saturate). No mountains at the ends: with no precision left the chunk
    at y = 0 came out as rock only.
  - Mesh benchmark's `SIDE` is `i64`: it only builds the world, outside what is
    measured.
  - Benchmarks, two runs each, before (5050c17) then after (criterion's middle
    estimate, development machine, all within 10%):
    `raycast/miss` 126.4, 126.5 ns → 125.8, 125.9 ns;
    `generate/surface` 108.4, 116.2 µs → 109.7, 109.9 µs;
    `generate/sky` 487, 508 ns → 480, 487 ns;
    `generate/deep` 1.390, 1.398 µs → 1.375, 1.381 µs;
    `mesh/culling/terrain` 267.0, 266.5 µs → 268.1, 268.8 µs;
    `mesh/culling/solid` 374, 372 µs → 374, 375 µs;
    `mesh/culling/checker` 987, 996 µs → 989, 995 µs;
    `mesh/culling/noise` 988, 991 µs → 994, 998 µs;
    `mesh/culling/empty` 14.1, 14.0 µs → 13.5, 14.0 µs;
    `mesh/naive/terrain` 836, 917 µs → 850, 850 µs;
    `mesh/naive/solid` 2.67, 2.91 ms → 2.66, 2.83 ms;
    `mesh/naive/checker` 962, 854 µs → 839, 851 µs;
    `mesh/naive/noise` 902, 971 µs → 924, 925 µs;
    `mesh/naive/empty` 14.4, 14.4 µs → 14.5, 14.4 µs.

## 2. perf(world): store chunks of a single block compactly
- Status: done
- Changes: `hive-world` (`chunk.rs`), `hive-worldgen` (`generate` compacts);
  ARCHITECTURE.md contract 1. Mesh and generation benchmarks before and after.
- Tests: the two forms of the same blocks are equal; replacing a mixed chunk
  with a single-block one leaves it compact; `set` expands and keeps the
  other blocks; a shared compact chunk does not change under a write; a deep and
  a sky chunk come out compact.
- Decisions:
  - The two forms are a private enum, `Storage::Uniform(BlockId)` and
    `Flat(Box<[BlockId]>)`. `Chunk::uniform` answers by form, not by content:
    a flat array of equal ids gives `None`.
  - `set`'s expansion is a `#[cold]`, never inlined `expand`, so that a write
    to an array stays small in the terrain's loop.
  - `blocks()` is one iterator type for both forms: a slice chained with a
    `repeat_n`, one of them empty, numbered once. Also tried, on an array of
    air: numbering each half made `mesh/naive/empty` 36 µs (from 14.4), a
    range with `get().unwrap_or` made `mesh/culling/empty` 27 µs, and a range
    with a masked index 31 µs (from 13). The chosen form costs
    `mesh/culling/empty` 4 µs.
  - `copy_from` keeps the target's array when both are arrays, and otherwise
    clones the source's form.
  - `replace_chunk` with equal blocks in the other form is still no change, so
    the chunk keeps its own form: one written by position back to a single
    block stays at 64 KiB until a replacement differs. Changing the form there
    would mean copying a shared chunk for no visible change.
  - `ChunkBlocks` gets no public method to tell its form (the plan lists only
    `compact` and `Chunk::uniform`): its `Debug` shows `compact: true`, which
    is how the `hive-worldgen` tests see a sky chunk, that no world holds.
    A test there also writes a single block one position at a time, the only
    case where `generate`'s call to `compact` changes the form.
  - `compact` scans with a short-circuit `all`. A branchless scan by runs was
    tried: `generate/surface` 119.7 µs → 118.3 µs, not worth the code.
  - Benchmarks, two runs each, before (462d771) then after (criterion's middle
    estimate, development machine):
    `generate/surface` 110.3, 110.0 µs → 119.6, 119.9 µs;
    `generate/sky` 502, 503 ns → 12.1, 12.1 ns;
    `generate/deep` 1.394, 1.396 µs → 14.2, 14.2 ns;
    `mesh/culling/terrain` 269.0, 268.7 µs → 258.1, 259.2 µs;
    `mesh/culling/solid` 375, 375 µs → 360, 363 µs;
    `mesh/culling/checker` 997, 992 µs → 975, 970 µs;
    `mesh/culling/noise` 999, 996 µs → 1001, 981 µs;
    `mesh/culling/empty` 13.1, 12.9 µs → 17.0, 17.3 µs;
    `mesh/naive/terrain` 845, 871 µs → 839, 898 µs;
    `mesh/naive/solid` 2.67, 2.67 ms → 2.67, 2.68 ms;
    `mesh/naive/checker` 839, 840 µs → 848, 869 µs;
    `mesh/naive/noise` 923, 932 µs → 899, 1125 µs;
    `mesh/naive/empty` 14.4, 14.4 µs → 14.5, 14.7 µs.
    The mesh cases are all flat arrays (written by position). Later runs on the
    same day read up to 20% higher on some of them for the old code as well
    (`mesh/naive/terrain` 1.02 ms), so that is the machine.
    `generate/surface` is 9% slower: the reused buffer no longer keeps its
    array, so each call allocates one (the likely cause, not measured apart).
    A generation job already made a new `ChunkBlocks` each time.

## 3. perf(mesh): skip the hidden inside of single-block chunks
- Status: done
- Changes: `hive-mesh` (`view.rs`, `culling.rs`), new benchmark case `buried`
  (target: at most 1 µs).
- Tests: the shared suite; a uniform chunk meshes identically to the same blocks
  not compacted, beside every kind of neighbour; `is_buried` is false with one
  neighbour missing, mixed, air or not opaque.
- Decisions:
  - The borders of an opaque single-block chunk are a function of their own,
    `mesh_borders`, which builds no scratch array: every block inside is
    hidden, and so is every face of a border block that does not point out of
    the chunk, so only the neighbours are read. A uniform block that is not
    opaque (or unknown to the table) takes the loop over every block, which
    shows its inner faces.
  - `is_buried` asks each of the seven chunks for its own id, so rock beside
    another opaque block is buried too. It goes by form, as `Chunk::uniform`:
    an array of equal opaque ids is not buried. A missing neighbour, the edge
    of the world included, is not buried, as the mesher draws that face.
  - `is_buried` reads more of a neighbour than its facing layer. ADR 0023 still
    holds, and the doc of `ChunkView` says why: it changes only the work done,
    never the mesh.
  - The early return for uniform air has no test: no public call leaves a
    world with a chunk of air stored as one block (`replace_chunk` removes air,
    and a write by position expands). It stays as the plan asks.
  - The test fixture of `hive-mesh` gains a second opaque block, `game:rock`,
    for a chunk buried among other blocks than its own.
  - "The same blocks not compacted" are made by writing air and the block back
    at one position, and every neighbour kind is put on all six sides and on
    each side among other kinds.
  - `buried` is in the list of chunks of the benchmark, so the naive mesher
    runs it too (2.67 ms, as `solid`). Its seven chunks are the only ones with
    neighbours; `replace_chunk` makes them compact.
  - Benchmarks of the culling mesher, two runs each, before (727dcf2, with the
    new case added) then after (criterion's middle estimate, development
    machine):
    `mesh/culling/buried` 315.6, 313.8 µs → 6.46, 6.49 ns (target: at most
    1 µs);
    `mesh/culling/empty` 17.1, 17.1 µs → 12.6, 12.6 µs;
    `mesh/culling/solid` 360, 358 µs → 352, 352 µs;
    `mesh/culling/checker` 1.056, 1.050 ms → 1.025, 1.044 ms;
    `mesh/culling/terrain` 257, 257 µs → 258, 258 µs;
    `mesh/culling/noise` 986, 986 µs → 988, 993 µs.
    The five old cases are flat arrays, which the change does not touch beyond
    one test of the form (`empty` moving is most likely code layout).
    A single-block opaque chunk with no neighbours, the border-only path,
    measured with a temporary case that is not committed: 357, 359 µs → 84.3,
    84.5 µs.

## 4. feat(hive): stream chunks in a sphere
- Status: done
- Changes: `hive` (`streaming.rs`, `world.rs`, `client/chunks/streamed.rs`; the
  map shows the slice at the centre's height for now), `hive-world` (`ColumnPos`
  removed), sandbox (`LAYERS` removed); ADR 0021 to `Superseded by 0025`;
  ARCHITECTURE.md terrain and streaming.
- Tests: the existing streaming tests, by chunk; nearest first in three axes;
  each chunk within the radius has its six neighbours; going down and back
  reloads nothing within the margin; edits kept at y = ±5000; the 64 and 256
  limits; the radius limit; the 1100 mixed chunks, after a regeneration too; a
  centre at the last chunk of an axis.
- Decisions:
  - A result counts towards the 64 when the chunk the world holds after it is an
    array (`Chunk::uniform` is `None`): the only public way to tell. Air is no
    chunk of the world, so it is free too, as is a dropped result. A kept chunk
    put back counts by the same test.
  - The constants are `MIXED_CHUNKS_PER_TICK`, `MAX_GENERATING` and
    `MAX_RADIUS` in `streaming.rs`.
  - A loaded chunk keeps `edited` as a flag (it was a set of heights), and the
    kept edits are one `Arc<Chunk>` per position.
  - `Streaming::statuses` became `slice_statuses` (`ChunkStatus`): the disk of
    `radius + 2` in x and z at the centre's height. The names `ColumnMap` and
    `client/map.rs` stay for step 6; the window's title is now "Chunks". The
    `World` methods are `receive_chunks` and `is_chunk_loaded`.
  - `surrounded` in `streamed.rs` asks for the chunk and its six neighbours,
    with a `neighbour` helper it shares with `written_since_arrival`; the list
    sorts by the distance in three axes. It still scans every chunk, and a
    buried one still takes a job: step 5.
  - The scene `streaming` cannot show "loaded, not meshed" until step 6: the
    slice at the camera's height (y 128..159) is all air. Its test asks for the
    other three states; `STREAMING_JOBS_PER_TICK` stays 40.
  - Tests that changed for the sphere: the streamed screenshot test runs 30
    jobs a tick (from 8, with which no meshing job ran before its 12 ticks were
    over, behind the chunks queued for generation); the sandbox's grass test
    uses view distance 8, since the sphere at 4 does not reach the ground that
    far to the sides from 4 chunks up; the budget test of the cache uses flat
    ground at the top of a chunk and counts the meshes that are not empty, since
    a solid world is now all buried chunks.
  - The 1100-chunk test centres at (0, 64, 200), the x and z of the sandbox's
    start, and changes the amplitude to 0 and back. It measured 845 mixed chunks
    with the default terrain and 1046 flat.

## 5. perf(hive): recheck only the chunks that changed
- Status: done
- Changes: `hive` (`streaming.rs` log, `client/chunks/streamed.rs`,
  `client/chunks.rs`); ARCHITECTURE.md. `--benchmark` before and after.
- Tests: after random arrivals, departures and edits the pending list and the
  cache's entries equal a full scan's; a hill regenerated as air leaves the
  screen; a cache too far behind scans everything; several ticks between two
  frames lose nothing; a world written before its first `stream` leaves no chunk
  on screen; a batch of 10 000 blocks in one chunk is one entry; a chunk whose
  neighbour left is no longer pending; a buried chunk uses no job; no empty mesh
  reaches the scene.
- Decisions:
  - The log is a private `ChangeLog` in `streaming.rs`: a `VecDeque<ChunkPos>`
    and the number of its first entry. `World::change_count` is the number a
    reader up to date passes to `changes_since`. A reset moves the numbers past
    the end, so that even a reader that had read everything is behind.
  - The log replaces `loaded_changes` and the cache's (version, count) key: it
    was their only reader. A chunk stored again with equal blocks is logged too,
    since the version it arrived at moves (`written_since_arrival` reads it).
  - `World::set_blocks` takes the batch's chunk positions, deduplicated, and
    marks each once. A write that changes no block is logged all the same: a
    recheck costs a few lookups. Without a request nothing is logged, and the
    cache does not read the log.
  - One `check` serves the recheck and the scan of every chunk, so that the two
    cannot differ. The recheck gathers the changed positions and their six
    neighbours, sorts and deduplicates them, takes them out of `pending` with a
    binary search, and checks each. The cache keeps the centre it last sorted
    around.
  - A chunk buried during a recheck while its job is in flight joins
    `overtaken` (not in the plan): once a neighbour leaves, the versions cannot
    tell the old result from the newer empty mesh, which it would replace.
  - `scene_chunks` knows the world streams from the cache having read the log
    (`is_streaming`): a world never stops streaming.
  - The meshing tests that needed jobs moved from the all-rock world, now wholly
    buried, to flat ground inside the chunks of height 0 (`ground`). The random
    test compares, with no job left, the pending list and entry versions after a
    recheck with those after a scan of the same cache, then that every
    surrounded chunk has the mesh made in place. It uses a xorshift, not a new
    dependency. Removing the neighbours from the recheck, or the departures from
    the log, was checked to fail it.
  - `--benchmark`, release, 1080p, three runs each, before (f1d8fb8) then after,
    development machine: mean 0.83, 0.83, 0.83 → 0.88, 0.89, 0.89 ms; 99th
    percentile 1.22, 1.24, 1.26 → 1.15, 1.16, 1.18 ms; maximum 6.75, 8.83, 6.91
    → 6.13, 7.08, 7.34 ms; no frame over 16.7 ms in any run. The targets of
    "Done when" (mean 1.5, 99th 2.5 ms) are met.
  - The mean rose by about 0.06 ms because empty meshes no longer reach the
    renderer: the same build sending them measured 0.82 ms mean, 1.21 ms 99th.
    The CPU does less without them (one sample: scene encoding 316 → 101 µs),
    and waits longer in `render.acquire` (78 → 399 µs). The painter draws
    nothing for an empty mesh either way, so this is taken to be how the
    swapchain paces a frame the GPU bounds (inferred, not proven).

## 6. feat(hive): show the chunks above and below on the debug map
- Status: done
- Changes: `hive` (`client/map.rs`, `client/debug.rs`, `app.rs`,
  `screenshot.rs`), sandbox (`STREAMING_JOBS_PER_TICK` measured again, now that
  a job is one chunk, so that `streaming` shows every state); ARCHITECTURE.md
  debug UI; the scene `streaming` in CLAUDE.md. Closes issue 21.
- Tests: each state in each view, with a chunk above and one below the centre;
  the outline of the centre and the dot of edits in both; the scene `streaming`.
- Decisions:
  - `ColumnMap` is now `ChunkMap`, with one list of cells per view; the module
    stays `client/map.rs`. `slice_statuses` takes a `Slice` (`Above` or `Side`)
    in `streaming.rs`, and `ChunkStatus::offset` is on the slice's two axes.
  - `ChunkCache::holds`, whose only reader was the map, became
    `has_something_to_draw`, `None` without an entry, on a `Geometry::is_empty`
    that `scene_chunks` uses too. Only the chunks shown are looked up, so the
    scan of every chunk is gone.
  - Issue 21, the metric: the panel builds the map inside `DebugPanel::run`'s
    stopwatch, so `Shown` carries the cache (`chunks`) instead of a map, and
    neither the window nor the screenshot can leave it outside `ui`.
  - Issue 21, the width: `Window::auto_sized`, which also covers `resizable`.
  - *Nothing to draw* is blue, sRGB (56, 104, 184), apart from the other four.
    The legend lists it last, after *drawn*: the two ways of ending.
  - The views are one point-pitch (5) apart on top of egui's item spacing:
    without it the two discs touch at their poles. They have no captions.
  - A view is `(2 * reach + 1) * 5 - 1` points wide, without the trailing gap
    (184 at view distance 16). It is not centred when the legend is wider,
    which only happens at view distances of a few chunks.
  - The map's test fixture is flat ground ending inside the chunks of height 0
    (it was solid rock, which is now all buried): one world then has drawn,
    air and buried chunks, above and below the centre.
  - The window's width is read in the test as its widest rectangle, the frame.
  - `STREAMING_JOBS_PER_TICK` stays 40. Measured with the two views, the scene
    shows the five states; pixels of each in the map's two views: waiting
    15232, generating 848, not meshed 240, drawn 176, nothing to draw 3120. The
    test asks for more than 32 (two squares) of each, in the rows above the
    legend.

## 7. feat(sandbox): add tall mountains and a vertical flight
- Status: done
- Changes: sandbox (`terrain.rs` slider ranges, `flight.rs`, `main.rs`:
  `--benchmark vertical`, scene `mountains` with amplitude 400 and wavelength
  1024); scene list in CLAUDE.md; ARCHITECTURE.md entry points.
- Tests: the flight's heights and speed; the command line; both benchmarks'
  specs; the scene's picture has ground and sky.
- Decisions:
  - The vertical flight is `Flight::vertical()` in `flight.rs`, a `Flight` like
    the recorded one, so that the pilot, the hold and `benchmark_of` serve both.
    Its numbers are constants there; the start is written out, not taken from
    `terrain::START`, so that moving the camera's start does not change what is
    measured. 1156 poses: the start and 1155 ticks (405 down, 750 up), each
    computed from its tick so that no error adds up.
  - `Command::Benchmark { vertical: bool }`; `vertical` is accepted only right
    after `--benchmark`. `Sandbox::benchmarking` takes the flight and makes the
    pilot with it. Both benchmarks keep the window title, so their reports do
    not say which flight they are of.
  - The scene's camera is `terrain::MOUNTAINS`, a `Start`, and its sliders
    `TerrainWorld::mountains()`. `declare` now takes each slider's default from
    the value the world holds: the first tick hands every parameter's value to
    the game, which would replace 400 and 1024 by the usual defaults.
  - The comments of `BASE_HEIGHT` and `START` and the test of the camera's
    start speak of the default sliders: with 512 of amplitude the ground can
    reach y = 576, above the camera. The start does not move, as the recorded
    flight starts near it.
  - The scene's test asks for background along the top and ground along the
    bottom, at the two sides and the middle. In the picture, the tips of two far
    peaks float above the ridge: their bases are outside the sphere of loaded
    chunks, which is centred on the camera's height (inferred from the sphere,
    not measured).
  - README.md gets the `--benchmark vertical` command too (not in the plan's
    list): it documents the other one.
  - Benchmarks, release, 1080p, three runs each, one at a time, development
    machine (RTX 3060). `--benchmark`: mean 0.89, 0.89, 0.89 ms; 99th
    percentile 1.18, 1.17, 1.16 ms; maximum 6.63, 6.88, 6.65 ms; no frame over
    16.7 ms. `--benchmark vertical`: mean 0.53, 0.53, 0.53 ms; 99th percentile
    1.04, 1.05, 1.04 ms; maximum 7.37, 7.30, 7.21 ms; no frame over 16.7 ms.
    The targets of "Done when" are met.
