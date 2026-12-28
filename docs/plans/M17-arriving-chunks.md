# Plan: M17 Arriving chunks cost the frame less

Status: Approved
ADRs: 0044
Implementer model: sonnet
Base: f7d4d27d0a16286019740988863e90d38570f837
Goal: chunks that arrive or leave no longer make a slow frame, most of all in a slow browser and at a long view distance.

You see:
The recorded flight in a browser slowed 4 times (`?benchmark&heavy`, or F in the game with
the panel open and the slowdown of the browser's developer tools) without the tall bars
that came each time the camera entered another chunk. On the panel, the gauge
`chunks.waiting` rises at each step and falls back to 0. The picture is the same: agents
check the scenes `terrain`, `streaming` and `editing`, the first and last with `--hosted`
too, one `--picture` of the page, and `panel` and `sound`, whose heights were chosen to fit
the panel's list, which gains a row.

Done when:
- `node scripts/web-benchmark.mjs benchmark [heavy] --slowed 4`, medians of three runs,
  taken in turns with step 1's commit, on the development machine (Brave, RTX 3060, 16
  logical processors). "Today" is the median of three runs of `main`, "prototype" the mean
  of two of the one described under Design, which had steps 2 to 5 in a simpler form and
  not step 6. "Page" is `frame.work` plus `jobs.messages`:

  | | today | prototype | target |
  |---|---|---|---|
  | work, 99th percentile | 12.5 ms | 9.9 ms | <= 10.5 ms |
  | page, 99th percentile | 14.7 ms | 13.3 ms | <= 13.5 ms |
  | loaded | 1.31 s | 1.48 s | <= 1.6 s |
  | heavy: work, 99th percentile | 23.4 ms | 12.4 ms | <= 13.5 ms |
  | heavy: page, 99th percentile | 23.4 ms | 15.4 ms | <= 16.5 ms |
  | heavy: loaded | 3.4 s | 3.7 s | <= 4.0 s |

- The same page not slowed, medians of three: work at the 99th percentile at most 0.3 ms
  above step 1's (some 2.7 ms; the browser's clock moves in steps of 0.1 ms).
- `cargo run --release -p sandbox -- --benchmark`, medians of three, frame time (the
  report's `mean` and `99th percentile`): <= 0.47 ms and <= 0.85 ms (M16: 0.45 and 0.76).
- No reference image changed. The quality gate passes.
- Manual: the owner flies in a browser and breaks blocks while chunks load: each edit
  shows at once.

Out of scope:
- The bursts of messages to and from the workers, the largest part left of the slowed
  page's slowest frames (5 to 8 ms after step 5). No milestone has it: the owner decides
  whether it becomes a roadmap item once the final numbers are known.
- `render.scene`, which grows with the chunks held, not with those that arrive: the
  roadmap's multi-draw item.
- The isolated slow frames of issue #28: the targets are on the frame's work, which the
  noise of the screen does not enter.
- Shares for mass edits and for light: the milestones that bring them.

Defaults taken without asking:
- The old bookkeeping is not kept beside the new (the owner's decision, against the rule
  of phase 2, as in M15): step 1's commit is what is compared with.
- The shares are constants, as `UPLOAD_BYTES_PER_FRAME` is, not settings: they change when
  things appear and not how the game looks, sounds or feels.
- `BTreeMap` stays everywhere: its order is what makes the world the same on every
  machine (ADR 0004).

Kept possible: several centres (portals, several players) each have a walk of their own,
and the queue of leaving chunks asks "too far from every centre?" where it now asks about
one. Positions stay `i64` chunk coordinates, and nothing assumes columns or a range of
heights.

## Design

A throwaway prototype on 62b286f split the slow frames of the slowed page. There are two
kinds (times at view distance 12):

| Part | Entering a chunk | 256 chunks arriving |
|---|---|---|
| walk over all 9200 offsets from the first (`Streaming::submit`) | 3.7 ms | - |
| unloading some 500 chunks, found among all those loaded | 2.5 ms | - |
| storing the blocks (`receive`) | - | 2.5 ms |
| looking at the changed chunks and their neighbours (`refresh`) | 2.5 ms | 2.1 ms |
| adding up the memory gauges (`record_memory`) | 0.4 ms (heavy 1.0 to 2.2) | 0.4 ms |
| sending meshing jobs, 64 KiB a mixed chunk | - | 4 to 12 ms, in the frame or between frames |

**The walk** (`hive`, `streaming.rs`). Every offset within some distance `d` of the centre
is before the cursor: `d = sqrt(squared(offsets[cursor]) - 1)`, or `d = radius + 1` once
the walk is over; with the cursor at 0 there is no `d`, and it stays at 0. Every chunk within `d` is loaded with the request's terrain or being
generated. When the centre moves by `m` (a distance in chunks), this still holds within
`d - m`, so the cursor goes to the first offset farther than that instead of to 0; in
doubt (rounding) the offset is walked again. It stays true for a chunk whose result is
dropped because the centre had moved away: it was then beyond `radius + 1`, hence beyond
`d`. A new definition, and a result still wanted (`accept`), set the cursor to 0 as today.
A new radius caps `d` at the new `radius + 1`.

**Unloading** (`streaming.rs`, ADR 0044). `leaving` is a first-in, first-out queue of
loaded chunks, with a set beside it so that none is in it twice. Invariant, after each
`update`: a loaded chunk that should leave (today's test in `unload`: beyond `radius + 2`,
or stale and beyond `radius + 1`) is in the queue. `update` does two things:

- *Collects*, if the request differs from the one it last collected for, whose centre,
  radius and revision it keeps (`request` can be called several times in a tick). If only
  the centre moved, by `m`, the candidates are the chunks around the centre last collected
  for, farther from it than `radius + 1 - m` and within `radius + 2`, in the order of a
  second list of offsets, one chunk wider; the test of distance to the new centre comes
  before any lookup. After a new radius or definition they are all the loaded chunks, in
  `ChunkPos` order, as today. Those that should leave and are not queued yet are appended.
- *Unloads* from the front until `max(64, n / 8)` chunks have left, `n` being the queue's
  length after collecting. One that should no longer leave is taken off the queue and
  costs nothing of the share.

A chunk leaves `loaded` only through the queue, so an entry is always a loaded chunk, and
the queue is never longer than `loaded`, even if the definition changes every tick.

**Looking at changes** (`streaming.rs`, `client/chunks/streamed.rs`, ADR 0044). The change
log becomes two of the same type: `streamed` (arrived, left) and `written` (the game's
writes). A frame reads `written` and the `outdated` results whole, then `streamed` in parts
of 64 entries, until it has read `max(64, waiting / 8)`, `waiting` being the unread entries
as the frame starts, and 1 ms has passed; the cache keeps a number for each log. A part
costs one `retain` over `pending`, as in the prototype, and `pending` is sorted once, after
the last part.

The 1 ms is a field of `ChunkCache`, with no limit as the default, which the window sets:
tests and every screenshot, the partly loaded ones included, read everything and no clock.
`finish_streamed` reads everything too.

Every check reads the world as it is now, so reading late, or a write before the arrival it
follows, is harmless, but for one thing: a chunk in `pending` may have lost a neighbour
whose entry is not read yet, and its mesh would show the faces between them for good. So
`submit` and `mesh_edits` ask again whether it is `surrounded`, and take it off the list if
not; the neighbour's return lists it again.

The `streamed` log keeps 32 768 entries instead of 8192 (at most 0.8 MB, taken only when it
grows): more than the 24 400 chunks loaded at view distance 16, so a jump cannot overrun a
reader that falls behind. If one is overrun all the same (a window hidden for long), it
looks at every chunk, as today. `written` keeps 8192.

**`chunks.waiting`**, a new gauge: the entries of `streamed` not yet read, plus the length
of the queue of leaving chunks. The benchmark's `loaded` needs it to be 0 as well as `jobs.in_flight`, which
can now be 0 between the last generated chunk and its mesh.

**Blocks as bytes** (`hive-world`, `chunk.rs`). An array of blocks is encoded as runs of
equal ids in storage order (a new tag, the number of runs, then a length and an id of 2
bytes each), or as today when there are more than 8000 runs, which would pass half the
array's size. A burst fell from 1.7 MB to 0.3 MB. Borders and single-block chunks stay as
they are. The bytes are no format (ADR 0043), so nothing stored changes. On native no byte
is made.

**The memory gauges.** `World::heap_bytes()` in `hive-world` is a sum kept as chunks are
added, changed and removed; `ChunkCache` keeps the same for its geometry. The gauges and
what they count do not change.

Tried in the prototype and left out, since the page's 99th percentile did not improve:
unpacking the workers' answers with a budget a frame; sending at most `max(8, pending / 8)`
meshes a frame; moving a generated chunk's blocks into the world instead of copying them.

Native and web run the same code; only the encoding matters on the web alone. No contract
changes its form. ARCHITECTURE.md's text on the stream, the log, the encoding and the
gauges changes with each step.

Dependencies: none.

## 1. feat(hive): report the page's time a frame
- Status: done
- Changes: `BenchmarkReport::page`, a `TimeSpread` of `frame.work` plus `jobs.messages` of
  each counted frame, printed after `work` (`client/benchmark.rs`); README. The commit
  body has today's numbers for every case of "Done when".
- Tests: a frame with both timings counts their sum, and one without messages its work
  alone; the printed report has the lines.
- Decisions:
  - `page` is a `TimeSpread` like `work` and printed with the same five figures (`page
    mean` to `page maximum`), by one function for both: the lines read side by side.
  - `SlowFrame::timing` (private) reads a frame's time of a metric, zero if absent, for
    both spreads. So a frame with messages and no `frame.work` counts its messages.
  - A frame's messages are those recorded in it, which arrived since the frame before
    (`jobs.messages`): they are added to that frame's work, with no shift.
  - ARCHITECTURE.md's text on the benchmark lists `page` too, though the step names only
    the README: it lists what the report holds.
  - Today's numbers were measured with this step's build, which is `main` but for the
    report, on the development machine (Brave, RTX 3060), medians of three:

    | | work p99 | page p99 | loaded |
    |---|---|---|---|
    | slowed 4 | 12.1 ms | 13.9 ms | 1.26 s |
    | heavy, slowed 4 | 23.1 ms | 23.1 ms | 3.11 s |
    | not slowed | 2.5 ms | 3.2 ms | 1.00 s |

    Native `--benchmark`: mean frame 0.43 ms, 99th percentile 0.64 ms (its runs: 0.75, 0.64,
    0.63).

## 2. perf(hive): walk only the chunks that came into reach
- Status: done
- Changes: the cursor after a move, in `streaming.rs`.
- Tests: over a seeded list of moves (steps, diagonals, jumps, returns, new radii, a new
  definition, several requests in one tick, with jobs finishing between them) every chunk within `radius + 1` is loaded
  with the right terrain once the stream is finished, and no chunk has two jobs. At radius
  12, one step from a finished walk walks under a third of the offsets; a cursor at 0 stays
  there.
- Decisions:
  - `Request::walked` gives the square of `d` (`None` with the cursor at 0) and
    `Request::resume` the new cursor, a `partition_point` over the offsets, which are sorted
    by distance. `squared` became a function, shared with `offsets`.
  - The test `sqrt(offset) + sqrt(move) <= d` is squared twice and done in integers, so
    there is no rounding, and none of the walking again "in doubt" that the Design allows.
  - A move of more than `radius + 1` chunks on an axis goes to 0 before anything is
    squared: a jump may be of 2^59 chunks.
  - A request that changes only the radius steps back by a move of 0: the cursor goes to
    the start of the shell it was in, or stays at the end of a smaller ball.
  - "No chunk has two jobs" is a `debug_assert!` in `accept`, that the result's chunk was
    in `generating`: the second of two results would find it gone, in any test, while a
    set cannot show a duplicate by itself.
  - The test of the moves also checks, after every tick, what the cursor promises (every
    offset before it is loaded with the terrain or being generated), and finishes the
    stream every seventh round only, so that moves happen with the walk at every stage.
    Its radii are 0 to 4, to keep it fast; its random numbers a seeded xorshift, as in
    `client/chunks/streamed.rs`.
  - Slowed 4 times, medians of three runs, before (step 1's commit) and after, in turns,
    on the development machine (Brave, RTX 3060):

    | | work p99 | page p99 | loaded |
    |---|---|---|---|
    | before | 12.2 ms | 15.1 ms | 1.27 s |
    | after | 9.8 ms | 13.4 ms | 1.26 s |
    | heavy, before | 23.6 ms | 23.6 ms | 3.09 s |
    | heavy, after | 15.3 ms | 19.0 ms | 3.06 s |

## 3. perf(hive): unload far chunks in shares
- Status: done
- Changes: the queue and its share in `streaming.rs`; the gauge `chunks.waiting`
  (`client/panel.rs`, `client/chunks/streamed.rs`), which counts that queue for now, and the
  benchmark's `loaded`, with its doc comment and the README; ARCHITECTURE.md.
- Tests: a step unloads at most the share in its tick, and after enough ticks exactly the
  chunks within `radius + 2` are loaded, over the moves of step 2; a chunk the centre comes
  back to stays loaded, with its edit and with no new job; one that waits to leave can be
  written and saved, and its edit is there when it loads again; stale chunks leave as
  today; `finish_loading` leaves none waiting; a jump empties in the ticks the rule gives;
  while the centre moves on every tick, the chunks queued first leave first and none stays
  for good; a definition that changes on every tick queues no chunk twice; two runs of the
  same moves unload the same chunks on the same ticks;
  `loaded` waits for the gauge.
- Decisions:
  - `LEAVING_PER_TICK` (64) and `LEAVING_SHARE` (8) are constants of `streaming.rs`, ADR
    0044's numbers. The client's share of step 4 is its own, in the client.
  - `unload` takes the share as an argument: `update` gives the rule's, `finish` `usize::MAX`,
    so that `Runner::finish_loading` takes everything through the same code.
  - `Streaming::collected` (the centre, radius and revision last collected for) replaces the
    flag `moved`: the comparison says both whether to collect and how.
  - The second list is `Request::kept`, `offsets(radius + 1)`. The start of the candidates
    is the walk's own test (`first_beyond`, now shared with `resume`): the offsets not
    within `radius + 1` less the move. Its overflow guard compares each axis with `walked`,
    a squared distance, which is looser than the reach and needs no second argument.
  - The test of whether a chunk leaves is `Request::leaves`, asked when collecting and again
    when its turn comes.
  - Collecting the shell relies on `loaded` not changing under a request other than the one
    collected for, which `Simulation::step` gives: results are taken before the tick's
    requests, and `update` follows them. Noted on `collect`; only a test that asks outside
    a tick could break it.
  - `WorldState::waiting` gives the client the queue's length, entries that will turn out
    not to leave included. `chunks.waiting` is recorded with `jobs.in_flight`, so only for a
    streamed world: the test shapes' panel (`panel`, `sound`) gains no row, and their
    heights stay; the scene `streaming` shows it.
  - The benchmark takes a frame without the gauge as 0 chunks waiting.
  - `hive-api`'s docs of `StreamArea::radius` and `World::stream` say that unloading takes
    some ticks (ADR 0044 amends ADR 0025 so).
  - The tests of a tick check the number that left exactly, `min(those too far, max(64,
    n / 8))`, `n` computed inside the tick from the state `update` will find, and the queue's
    invariant after it. The moves of step 2 became `Wander`, shared by the three tests.
  - Measured on the development machine (Brave, RTX 3060), medians of three runs, before
    (step 2's commit) and after, in turns. Slowed 4 times alone is not better yet, and the
    heavy page is worse: the client still looks at all the changes at once (step 4) and adds
    up the gauges in every frame that changed (step 6).

    | | work p99 | page p99 | loaded |
    |---|---|---|---|
    | before | 10.6 ms | 12.4 ms | 1.27 s |
    | after | 11.3 ms | 12.9 ms | 1.23 s |
    | heavy, before | 14.9 ms | 18.7 ms | 3.14 s |
    | heavy, after | 13.4 ms | 20.3 ms | 3.11 s |
    | not slowed, before | 2.4 ms | 3.2 ms | 1.06 s |
    | not slowed, after | 2.5 ms | 3.2 ms | 1.02 s |

## 4. perf(hive): look at streamed changes in shares
- Status: done
- Changes: the two logs (`streaming.rs`, `world.rs`), the reader
  (`client/chunks/streamed.rs`), `chunks.waiting` with the unread entries;
  ARCHITECTURE.md.
- Tests: with no time, a frame reads the least share, or an eighth of a long queue; an edit
  made while thousands of changes wait is drawn by the next frame, its neighbours too (ADR
  0023); a chunk whose unloading is not read yet keeps its mesh, and loses it once read;
  a listed chunk that lost a neighbour, unread, is not meshed, by a job or in the frame, and
  is once the neighbour returns; reading in shares ends with the same meshes as reading at
  once; a jump at radius 16 looks at no chunk twice over (`scans` stays 1); a log that was
  overrun leads to one look at everything. The tests there are, those of partly loaded
  pictures included, set no limit and stay as they are.
- Decisions:
  - `ChangeLog` keeps its length as a field (`STREAMED_LOG_LENGTH`, `WRITTEN_LOG_LENGTH`) and is
    `pub(crate)`: `WorldState::streamed_log` and `written_log` replace `change_count` and
    `changes_since`, which two logs would have made four methods. `since` gives a
    `VecDeque::range`, so that reading in parts does not walk what was read.
  - `CHANGES_PER_PART` (64) is both the part and ADR 0044's least share, since a frame always
    reads one part; `CHANGE_SHARE` is the eighth, of what is unread as the frame starts. The
    share is rounded up to whole parts.
  - The 1 ms is `CHANGE_TIME_PER_FRAME` in `client/chunks.rs`, set by the window's
    `limit_change_time`. It is counted from the start of `refresh`, the writes and outdated
    results included, so they shorten what is left for streaming, never the least share.
  - `refresh` takes the limit as an argument, so that `finish_streamed` reads everything from a
    cache that has one too.
  - With no limit the log is still read in parts: one path, at the price of a `retain` over
    `pending` for each part of a scan-free finish.
  - `mesh_edits` asks `surrounded` only of the chunks it would mesh, and `submit` only of those it
    would give a job: a long `pending` costs no lookups for the rest.
  - `chunks.waiting` adds the unread entries to the queue's length; the writes are never unread
    after a pass. `mesh_all` of the tests now also waits for nothing unread.
  - The test of the lost neighbour calls `submit` and `mesh_edits` alone, the only way to hold
    the neighbour's entry unread for certain. The test of the overrun uses terrain of air, the
    quickest to load twice at radius 16; its chunks are logged all the same.
  - Measured on the development machine (Brave, RTX 3060), medians of three runs, before
    (step 3's commit) and after, in turns. The heavy page is not at its target yet: steps 5
    and 6 are left.

    | | work p99 | page p99 | loaded |
    |---|---|---|---|
    | before | 10.5 ms | 14.0 ms | 1.28 s |
    | after | 9.4 ms | 12.8 ms | 1.31 s |
    | heavy, before | 13.4 ms | 19.9 ms | 3.02 s |
    | heavy, after | 11.7 ms | 18.3 ms | 3.31 s |
    | not slowed, before | 2.6 ms | 3.3 ms | 1.02 s |
    | not slowed, after | 2.7 ms | 3.6 ms | 1.08 s |

## 5. perf(world): send blocks as runs
- Status: done
- Changes: `ChunkBlocks::encode` and `decode` in `hive-world`.
- Tests: terrain, one block changed, a checkerboard (over 8000 runs), exactly 8000 and
  8001 runs, and an array of equal ids come back equal and in the same form; terrain takes
  under a quarter of 64 KiB. The gates `worldgen-wasm` and `mesh-wasm` pass unchanged.
- Decisions:
  - The layout is tag 3, the number of runs (`u16`), then each run's length and id (`u16`,
    `u16`), little-endian as the other encodings. A run is at most 32 768 long, which fits.
  - `MAX_RUNS` (8000) is the Design's number: 4 bytes a run keeps it under half of the
    array's bytes.
  - `encode_runs` writes the runs as it counts them and truncates what it wrote at run
    8001, so that there is one pass and no scratch buffer for the usual case.
  - `decode_runs` asserts that the runs add up to a chunk, since a shorter array would break
    `Storage::Flat`; `decode` already may panic on bytes `encode` did not write.
  - The terrain of the test is made by hand, hills of three layers: `hive-world` cannot use
    the generator, which depends on it.
  - The scan for runs costs the page's thread more than copying the array did: slowed 4
    times, the mean of `work` rose by some 0.2 ms (2.52 to 2.72), while its 99th percentile
    stayed within the target and the page's fell. A faster scan (several ids compared at a
    time) was not tried.
  - Measured on the development machine (Brave, RTX 3060), medians of three runs, before
    (step 4's commit) and after, in turns. The heavy page is 0.2 ms above its target:
    step 6 is left.

    | | work p99 | page p99 | loaded |
    |---|---|---|---|
    | before | 9.3 ms | 13.4 ms | 1.29 s |
    | after | 9.7 ms | 12.1 ms | 1.24 s |
    | heavy, before | 11.8 ms | 17.9 ms | 3.26 s |
    | heavy, after | 12.0 ms | 16.7 ms | 3.45 s |
    | not slowed, before | 2.7 ms | 3.4 ms | 1.08 s |
    | not slowed, after | 2.5 ms | 3.3 ms | 1.02 s |

## 6. perf(hive): keep the memory gauges as sums
- Status: done
- Changes: `World::heap_bytes` in `hive-world`; `client/chunks.rs`, `streamed.rs`;
  ARCHITECTURE.md.
- Tests: after a list of writes, replacements, removals and expansions the sum equals the
  one added up chunk by chunk; the same for the cache over meshing, editing, a changed
  drawing and unloading.
- Decisions:
  - `World::heap_bytes` is a field that `set_blocks`, `replace_chunk` and `remove_chunk` keep,
    the only methods that change `chunks`. A chunk given away (`share_chunk`) and then
    replaced or removed is no longer counted, as when the chunks were walked.
  - The cache's sum is in a new type, `Entries`: the map and the bytes of its geometry, in a
    module of its own (`client/chunks/entries.rs`, from the review), since private fields
    declared in `chunks` would be open to it and to `streamed`. It derefs to the map for reading and has no `DerefMut`, so that only
    `insert`, `change`, `remove` and `retain` can change an entry, each of which keeps the
    sum: a new place that changes one cannot forget it.
  - `Entries::change` looks the chunk up twice, for the bytes before. It is called for the
    meshes made in the frame and by a world built in place, which are few.
  - The old `block_bytes` of the cache, a sum remembered by the world's version, is gone.
  - The tests compare each sum with one added up again, after every operation. The cache has
    one test for a world built in place (all four drawings, a chunk that leaves) and one for
    a streamed one (jobs, meshes in the frame, a changed drawing, unloading).
  - Measured on the development machine (Brave, RTX 3060), medians of three runs, before
    (step 5's commit) and after, in turns. Every slowed target of "Done when" is met, and
    the page not slowed is not above step 1's.

    | | work p99 | page p99 | loaded |
    |---|---|---|---|
    | before | 9.3 ms | 11.7 ms | 1.24 s |
    | after | 9.1 ms | 11.5 ms | 1.24 s |
    | heavy, before | 11.9 ms | 16.4 ms | 3.44 s |
    | heavy, after | 10.8 ms | 15.2 ms | 3.13 s |
    | not slowed, before | 2.5 ms | 3.4 ms | 0.97 s |
    | not slowed, after | 2.4 ms | 3.3 ms | 0.96 s |

Every `perf` step's commit body has the slowed and the heavy slowed run before and after.
