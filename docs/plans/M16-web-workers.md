# Plan: M16 Web Workers

Status: Approved
ADRs: 0043 (builds on 0008, 0020, 0023, 0025, 0037, 0038)
Implementer model: sonnet
Base: b611bcd
Goal: on the web, chunks are generated and meshed in Web Workers, measured by a
benchmark that runs in the browser.

You see:
In a browser, the terrain fills in sooner and the panel's bars stay low while flying.
The panel shows `jobs.threads` and, on the web, a switch `web workers` that moves the
work back to the page's thread, live. The address `?benchmark` flies the recorded
flight and shows its report in the page. Agents check with the script of step 2, which
also saves a picture of the page, and with `--screenshot panel` for the new line.

Done when:
- The browser benchmark, release, the final commit with `workers=0` against 4 workers,
  medians of three runs each, taken in turns, nothing else running, on the development
  machine (RTX 3060, 16 logical processors, Brave, 1080p). *None* and *prototype* are
  one run each, two at a time. "Slowed" slows the page 4 times, not the workers (ADR
  0043). "Heavy" is view distance 16 and 8 octaves, the sliders' maxima. The four cases
  are as is, slowed, heavy, and heavy and slowed. "Page" is the page's thread a frame:
  `frame.work` plus `jobs.messages`.

  | case | figure | none | prototype | target |
  |---|---|---|---|---|
  | as is | p95 of work | 4.5 ms | 1.2 ms | ≤ 2.5 ms |
  | as is | page, mean | 0.97 ms | 0.96 ms | ≤ 1.1 ms |
  | slowed | loaded | 4.5 s | 1.5 s | ≤ 2.5 s |
  | slowed | p95 of work | 10.8 ms | 4.5 ms | ≤ 7 ms |
  | slowed | page, mean | 4.1 ms | 3.7 ms | ≤ 4.1 ms |
  | heavy | p95 of work | 6.7 ms | 2.9 ms | ≤ 4.5 ms |
  | heavy, slowed | loaded | 11.1 s | 3.7 s | ≤ 6 s |

- `workers=0` is no worse than the commit of step 2 in the same figures, within 10 %.
- The desktop's recorded flight is unchanged: mean ≤ 0.46 ms, 99th percentile
  ≤ 0.85 ms (0.45 and 0.78 at M15).
- `web-benchmark.mjs --forbid-workers`, which serves the page with the header
  `Content-Security-Policy: worker-src 'none'`, gives a report with `jobs.threads` 0 and
  `loaded` set. In Brave a worker so refused is an `error` event, not an exception.
- The script's picture of the page shows the terrain whole, with workers and without.
- `scripts/check.sh` passes, and so does `trunk build`.
- Manual: the owner flies in a browser, turns `web workers` off and on, moves the
  terrain's sliders, breaks and places blocks, and sees nothing out of place.

Out of scope:
- The slowest frames of a slowed page (99th percentile about 15 ms, with workers or
  without): storing arrived chunks and listing those to mesh, on the page's thread. Its
  own item of phase 2, added to the roadmap with this plan.
- Decoding saved edits in a worker: few chunks, and it needs the names of the blocks.
  It stays a closure, on the page's thread. No milestone.
- Shared memory (ADR 0043).
- The open issues but the first two items of #22 (step 3). #44 (`trunk serve` does not
  rebuild when the engine changes) stays: the benchmark builds with `trunk build`.

Defaults taken without asking:
- Workers: the logical processors the browser tells less 2, between 1 and 4. With the
  page slowed, 2 loaded in 1.8 s, 4 in 1.5 and 8 in 1.5.
- How jobs are shared out ("Send" below), 16 a worker included, is the prototype's.
- A frame's time in a browser follows the screen, so the report judges a frame by its
  work, `frame.work`, on both platforms.
- The browser benchmark flies the first 300 ticks after the hold, 10 s, so that a run takes
  about 20 s; `ticks=1800` flies all of it, in over a minute. It is no gate: it needs a GPU, a
  Chromium browser and Node 22, for its `WebSocket`.
- `web workers` is no `Setting` of the Game API: it changes how fast a chunk comes,
  never what is in it, and belongs to whoever measures.

Intentions of the roadmap:
- *Structures that move, dimensions:* a mesh job holds blocks and a table and no
  position; a generation job holds its own definition, so worlds can share workers.
- *Geography of the game:* a job names its code by function, so stages in a mod's module
  need their module started in each worker first (ADR 0043).

## Design

**`hive-jobs`** (layer 0).

```rust
/// A job that can run in another copy of the program (ADR 0043).
pub trait PortableJob: Send + 'static {
    type Output: Send + 'static;
    fn run(&self) -> Self::Output;
    fn encode(&self, out: &mut Vec<u8>);
    fn decode(bytes: &[u8]) -> Self;                  // panics on others' bytes
    fn encode_output(output: &Self::Output, out: &mut Vec<u8>);
    fn decode_output(bytes: &[u8]) -> Self::Output;
}
impl<T: Send + 'static> JobGroup<T> {
    /// `finish` adds what need not travel; it runs with the job on native, and on
    /// the page's thread on the web.
    pub fn submit_portable<J: PortableJob>(
        &mut self, job: J, finish: impl FnOnce(J::Output) -> T + Send + 'static);
}
impl Jobs {
    pub fn threads(&self) -> usize;                   // on the web, workers taking jobs
    pub fn set_workers(&self, on: bool);              // the web's; nothing on native
    pub fn take_message_time(&self) -> Duration;      // zero on native
}
```

On native, and in a pool of `Jobs::inline` anywhere, `submit_portable` is `submit` of a closure
that runs the job and then `finish`. Only `Jobs::new` on the web has workers (`web.rs`,
`worker.js`). `threads` is then the workers that are ready, and 0 while they are off; `run_one`,
which today does nothing when `threads` is not 0, runs there the oldest entry that no worker
will take, as "Send" says. A queued entry is a closure or a portable job:

- *Start.* The first portable job makes the workers and sends each the compiled module.
  A worker answers `ready`. If making one throws, or it reports an error before `ready`,
  it is dropped.
- *Send.* `run_pending` first sends, then runs here, within its budget, the oldest entry that no
  worker will take: a closure, or any if no worker is ready or `set_workers(false)`. While jobs
  are queued, the ready worker with the fewest unanswered gets a message, if it has 8 or fewer:
  as many as bring it to 16, but no more than the queue divided by the ready workers, rounded
  up. So few jobs spread out. Under a long queue a worker gets 16, answers them all at once and
  waits for the next 16: the prototype's numbers have that pause in them. A message is one
  buffer with the jobs' bytes, transferred, and each job's function and length.
- *Receive.* A worker answers each message once: one buffer with the outputs, in the order
  sent, and each one's length and time. `worker.js` measures the time, with
  `performance.now()` around the call, since the program in the worker has no clock; it is
  `Finished::time`. The page decodes each output, runs `finish`, puts the result in the
  group's channel and sends more. The time this takes, outside any frame, adds up for
  `take_message_time`.
- *Kept until answered.* The page holds each job it sent. `wait_next` cannot wait for a message,
  so it runs jobs here until one of its group's is done: first those sent, oldest first, then
  those queued, workers or not. An answer to a job already done is dropped.
- *End.* Dropping the pool's last handle terminates its workers. Their callbacks hold it
  weakly, or it would never drop. `set_workers(false)` leaves them idle, with their memory;
  what they were sent still arrives.
- *A panic in a worker* stops that instance, by a trap. A panic hook the exports install
  keeps the message; the script answers with the outputs it has and that message, or the
  trap's own text where there is none (no memory, no stack). The worker is dropped and its
  jobs not yet run return to the queue. A web build cannot unwind, and `resume_unwind` there
  stops without a word, so `JobGroup` panics anew with the text when the result is taken:
  the page ends with it in the console, as after a panic on its own thread.

The exports, `wasm32` only: `hive_job_input(len) -> *mut u8` (a kept buffer resized),
`hive_job_run(function, len)`, `hive_job_output() -> *const u8` and `hive_job_output_len() ->
usize` (the output or, after a trap, the panic's message; emptied as a job starts, so that a
trap with no message does not show the output before it). The script takes `memory.buffer` anew
after each call, since a job can grow the memory, which detaches the old one: the prototype hung
on this. The function sent is `run_encoded::<J>`, a `fn(&[u8], &mut Vec<u8>)`; `hive_job_run`
turns the number back with one `transmute`, whose `SAFETY` says that only a page of this same
module sends it. Miri cannot run this; the Node test does.

**Encodings**, little-endian, field by field, next to the private data they read:

- `hive-world`: `BlockId::to_bits`/`from_bits` (only for ids of the same registry, inside
  one program); `ChunkBlocks` and `Chunk` as one id or 32 768; `Chunk::encode_border(face)`,
  the 1024 blocks of one border or the one id, whose decoded chunk is air elsewhere. A
  chunk stored as one block stays so, which `ChunkView::is_buried` reads.
- `hive-worldgen`: `WorldGenDef`, taken apart whole, so a new setting does not compile until
  it is encoded.
- `hive-mesh`: `ChunkSnapshot` (the chunk, the six borders that touch it, as `ChunkView`
  allows a mesher to read, and the table) and `ChunkMesh`.

**`hive`** (layer 4). `GenerateChunk` (`streaming.rs`: the definition, the position and the
shared `Generator`, which `decode` makes from the definition) and `MeshChunk` (`streamed.rs`:
snapshot and drawing) implement `PortableJob`, with no `cfg`. Everything else a result carries
stays in `finish`.

- `BenchmarkReport` gains `work` (mean, median, 95th and 99th percentile and maximum of
  `frame.work`) and `loaded: Option<Duration>`, from the first frame drawn to the first
  with no job in flight after one had some. `Benchmark` gains `workers: bool`.
- `hive::benchmark_served(served, options, &Benchmark)`, web only: fetches the module as
  `run_served` does, with no build file, and plays it measured. `Benchmark::size` is asked of
  the canvas, whatever the page's, and checked as on desktop (the prototype's canvas was
  1920×1080 in a page of 1904×935). At the end the report goes to the log and to a
  `<pre id="hive-report">`.
- `hive::page_query(name) -> Option<String>` reads the page's address, over `hive-platform`.
- Metrics: the gauge `jobs.threads` and the timing `jobs.messages`, recorded in the frame
  after. The settings group `jobs`, with the toggle `web workers`, shown on the web only.

**Sandbox.** The option `opening` takes `benchmark`, and `octaves` and `view_distance` take
numbers. `page.rs` reads `?benchmark` and, only with it, `heavy`, `ticks=<n>` and `workers=0`;
the flight's rate and hold are written out there and compared by a test, as its options are.

Contract 2 of ARCHITECTURE.md changes; so does "Native and web".

Dependencies: none new to the workspace. `hive-jobs` takes `js-sys`, `wasm-bindgen` and
`web-sys` (features `Worker` and `ErrorEvent` added) on `wasm32`, and
`wasm-bindgen-cli-support` for its tests.

## 1. feat(hive): report a frame's work and the loading time
- Status: done
- Changes: `hive` (`benchmark.rs`), README (the report); ARCHITECTURE.md.
- Tests: the percentiles of `work` over given frames; a frame without `frame.work` counts as
  zero; `loaded` is absent with no job ever in flight, and is not set by the frames before
  the first job; the report's text.
- Decisions:
  - `work` is a public `TimeSpread` (mean, median, 95th and 99th percentile, maximum), exported
    by `hive`; the report's own frame times are computed by it too, so there is one nearest-rank
    rule. Their fields and values are unchanged, and no 95th percentile of the frame time was
    added.
  - `work` is read from each counted frame's kept timings (`frame.work`), so the run keeps
    nothing more per frame; a frame without it is zero. `frame.work` stays in the averages.
  - `loaded` runs from the start of the first frame the benchmark is given (the first with a
    renderer) to the start of the first frame whose own `jobs.in_flight` is 0 after one above 0:
    start to start, as frame times are. Frames of the skipped ticks count, since that is when a
    world loads. A frame with no such gauge says nothing, and the first result is kept, so
    chunks streamed later do not move it.
  - The report's text has five `work ...` lines after the `over` line, one figure a line, then
    `loaded: N.NN s`, in seconds as the plan's table; the line is left out when `loaded` is
    absent, as the GPU's section is with no times.

## 2. feat(hive): run the benchmark in a browser
- Status: done
- Changes: `hive` (`benchmark.rs`, `served.rs`, `client.rs`), `hive-platform` (the query, the
  report in the page), `sandbox-game` (options), `sandbox` (`page.rs`),
  `scripts/web-benchmark.mjs`, README and CLAUDE.md (the script); ARCHITECTURE.md. The script
  serves a built page, opens it in an installed Chromium browser (`BROWSER`, or the usual
  places) without a window and with a profile of its own that it deletes, sets the page to
  1920×1080 at a scale of 1, and prints the report. It fails with the page's error. It ends the
  browser it started, also when it fails or takes 45 s more than its ticks do. Options: the
  page's words, `--slowed 4`, `--forbid-workers`, and `--picture <file>`, which takes the page
  as it is after 10 s, with or without `benchmark`.
- Tests: the query's parsing (absent, empty, a number, not a number); the page's constants
  against the game's; the options reach the terrain; a size change while measuring
  interrupts. By hand: the script's four cases.
- Benchmark: the four cases, in the commit body: the baseline.
- Decisions:
  - `page_query` and `show_report` are in `hive-platform`'s `window.rs`, beside
    `show_fatal_error`, whose way of adding an element they share; the parsing (`query_value`)
    is pure, so desktop tests it. Nothing is percent-decoded: the words are words and numbers.
    `hive::page_query` is a function of its own over it, for its docs.
  - The report reaches the page from the app's last measured frame (`BenchmarkRun::publish`,
    web only, since `benchmark` is refused there): the log, and `<pre id="hive-report">` over
    the canvas. `benchmark_served` lives in `served.rs`, and shares with `run_served` the fetch
    and making of the game (`fetch_game`).
  - The canvas needed no change: winit's `with_inner_size` sets its size inline, which wins
    over `index.html`'s CSS (seen in the script's picture and in runs that did not fail with
    `WindowSize`). "A size change while measuring interrupts" is the existing
    `a_window_hidden_or_resized_while_measuring_interrupts`: the page takes the same path.
  - `opening=benchmark` is a sixth `Opening`, the recorded flight in the terrain and nothing in
    other worlds, as `mountains`. `octaves` and `view_distance` apply to any terrain opening,
    after it: a number is clamped to the slider's range (a default outside it is refused by
    `Setup::param`), and a text that is no finite number is ignored, as other wrong options.
    `workers=0` is read in step 6, with `Benchmark::workers`.
  - The page writes out the canvas size and the budget of desktop's `--benchmark` besides the
    flight's rate and hold; a test compares the whole `Benchmark` with `benchmark_of`, now
    `pub(crate)`. A `ticks` that is not a whole number above zero is the default 300.
  - The script takes only the words the page knows, so that a mistyped one does not measure
    something else; `benchmark` is one of them, and without it `--picture` is needed. It reads
    the built page from `examples/sandbox/dist`, on `127.0.0.1` at a free port, and finds Brave
    first, the browser of "Done when". The page fails the run with `#hive-error` or an uncaught
    exception (a trap), with what it logged as errors; not with a logged error alone, which the
    engine also uses for what it survives. The browser is closed by the protocol, and its
    process tree killed if that takes 5 s.
  - Headless Brave paces frames at 10 ms on the development machine, not at the screen's rate:
    a run of 300 ticks counts about 1000 frames. The figures "Done when" compares are of work
    and loading.

## 3. feat(jobs): take jobs that can be sent as bytes
- Status: done
- Changes: `hive-jobs` (`portable.rs`, `group.rs`, `pool.rs`), the first two items of #22;
  ARCHITECTURE.md (contract 2). No worker yet.
- Tests: a portable job gives its result on threads and inline, in order with closures; its
  panic reaches who takes the result; `finish` runs once; no byte is made on native. From
  #22: a pool starts no thread before its first job; a dropped group's queued jobs run and
  their results are thrown away.
- Decisions:
  - `submit_portable` is `submit` of a closure that runs the job and then `finish`, on every
    platform for now, so the queue stays one of closures: the entry that keeps a portable job
    apart, `set_workers` and `take_message_time` come with the workers that need them.
  - So `Finished::time` includes `finish` where the job runs in place, and a panic in either is
    the job's panic.
  - "No byte is made on native" is tested by a job whose four encoding methods panic.
  - `pool.rs` changes only by #22's first test, which reads `Workers` and so is a unit test.
    #22's second item already had its test (7e84861,
    `dropping_a_group_that_is_not_the_last_handle_leaves_its_queued_jobs_to_run`): kept as it is.
    With the first one, every item of #22 is done.

## 4. feat(hive): make generation and meshing portable
- Status: done
- Changes: `hive-world`, `hive-worldgen`, `hive-mesh` (and an example, `mesh_cases`), `hive`
  (`streaming.rs`, `streamed.rs`), `check.sh` (the gate, and `clippy-wasm` names the example)
  and a script beside `wasm-fingerprint.mjs`, CLAUDE.md (the gate); ARCHITECTURE.md (contract
  1).
- Tests: for each job, run from its bytes gives what running it gives: generation over the
  cases of the determinism test; meshing with both meshers over the cases of
  `tests/meshers.rs`, with neighbours missing, of one block and mixed. A border survives for
  each face and touches no other layer; one-block chunks stay so; `is_buried` agrees.
  A new gate, `mesh-wasm`, runs both meshers from bytes in Node, in a build whose every
  import throws, and compares with running them in place. Generation is covered already:
  `worldgen-wasm` loads a module that has no import at all.
- Benchmark: the desktop's flight, one run before and after.
- Decisions:
  - Every `decode` of the data crates takes `&mut &[u8]` and moves it past what it read, so
    that one encoding sits inside another; `ChunkMesh` has its record count first for the same
    reason. Bytes that are too short or wrong panic, as `PortableJob::decode` allows.
  - `ChunkBlocks` is encoded as a tag byte and then: one id (stored as one block), all 32 768
    in storage order (an array, even of equal ids, so the form survives), or a face's index
    and its 1024 ids. `Chunk::decode` reads all three, through `ChunkBlocks::decode`.
  - A decoded `Chunk` has version 0 and border versions 0 whatever it holds: no mesher reads
    them, and no world takes a `Chunk`, so it cannot enter one.
  - `ChunkSnapshot` is the chunk, then per face a byte "there is a neighbour" and the border
    of the face's opposite, then the table. The table is the block count and, per block, a
    byte "opaque" and the two words of its six looks; the colors are derived again, as
    `BlockTable::new` derives them.
  - `MeshChunk` sends its drawing as one byte, `ChunkDrawing::index`.
  - `GenerateChunk::run` shares the request's `Generator`; `decode` makes one a job (a box of
    one stage: nothing next to the 32 768 blocks). A saved edit stays a closure, and both
    paths build `Generated` with one closure.
  - `BlockId::from_bits` is public, so the invariant "only a registry makes a `BlockId`" now
    says only a registry gives a new one. A forged id is refused by `World`'s writes.
  - The determinism cases are compiled into `hive`'s tests by `#[path]`, as the wasm example
    does; `Case::request` was split out of `Case::generate`. No hash changed.
  - The cases of `tests/meshers.rs` go through bytes in a helper beside the greedy check
    (`assert_survives_bytes`), for the culling and greedy meshers, the two of a streamed
    world.
  - `mesh_cases` has chunks of its own: five arrangements (mixed, one block, missing and
    buried) times the two meshers. The script fails on an import that is no function, on no
    case and when every mesh is empty. `check.sh` shares one shell function between
    `worldgen-wasm` and `mesh-wasm`.
  - README's line on what Node is for names the new gate.
  - Desktop flight, RTX 3060, runs taken in turns of the commit before and this one: mean 0.44
    and 0.44 ms, 99th percentile 0.76 and 0.76 ms, work 95th 0.50 and 0.49 ms, loaded 1.19 and
    1.19 s. A first run before the change, taken alone, gave 0.43, 0.60, 0.44 and 1.18, and
    two more after it gave 99th percentiles of 0.76 and 0.74: the machine's state moves the
    percentiles that much.

## 5. feat(jobs): run portable jobs in web workers
- Status: done
- Changes: `hive-jobs` (`web.rs`, `worker.js`, `group.rs`, `examples/job_cases.rs`, `tests/`),
  `Cargo.toml`, `scripts/node_example.rs` (awaits what the export returns, prints a last line
  once it is done and fails without that line, so a case that never ends is no pass; and runs an
  example that must fail, giving its errors), `check.sh` (`clippy-wasm` names the example),
  `hive` (`app.rs`, `panel.rs`: `jobs.messages`, which the benchmark needs); ARCHITECTURE.md.
- Tests, in Node through `scripts/node_example.rs`, whose worker threads a small script of the
  test dresses as the browser's `Worker`, so that the real `worker.js` runs: results equal those
  of running here; an output large enough to grow the worker's memory; more jobs than a message
  holds, and few jobs shared between the workers; `threads` before, while and after they are
  ready; dropping the pool ends them, which lets Node end; `wait_next` ends with more jobs than
  the workers hold, and their late answers are dropped; with no `Worker`, with one that throws
  and with one that fails before `ready`, every job runs here; `set_workers(false)` sends no
  more; `jobs.messages` is recorded only when there is any. In a run of its own that must fail:
  a job that panics, whose message Node prints (the example installs a panic hook, as a page
  does).
- Benchmark: the four cases, against step 2's.
- Decisions:
  - The queue holds an `Entry`: a closure, or, on `wasm32` only, a `Movable` (in `web.rs`): the
    job, its `finish` and its sender behind one trait object. So `web.rs` holds all that knows
    the job's type, and native compiles the queue of closures it had.
  - The workers are a `RefCell` in the `Pool` (`Option<Web>`, set by `Jobs::new`), which makes a
    pool `!Send` in a browser; nothing needs it to be. No borrow is held while a job or a
    `finish` runs.
  - A pool with workers queues every portable job, also when none could be made: `run_one`
    runs them. `wait_next` goes through `Pool::run_one_for_wait`.
  - A worker lost for any reason, after `ready` too, or because the browser refused a message,
    is dropped and its jobs return to the front of the queue. None is made in its place.
  - The error callback calls `preventDefault`, so that a refused worker is not reported as an
    error of the page's, which the benchmark script would fail on; that is what the
    `ErrorEvent` feature is for. Nothing of the event is read: a refusal is a plain `Event`.
  - The script's `blob:` address is kept while the pool lives and revoked with it, not after
    `new Worker`, since a worker loads it later.
  - `hardwareConcurrency` is read from the global object's `navigator` through `js_sys`, which
    Node has as a page does, and needs no `web-sys` feature. Missing, it is 1.
  - `worker_count` of native is shared, with the most as an argument.
  - `hive_job_run` is `unsafe extern "C"` with a `# Safety` section, as its number is the
    caller's duty. The job's input and output are taken out of their `thread_local`s while it
    runs, so the panic hook can write the message into the output.
  - A message's `panic` is the field that says the worker's instance stopped: the job after the
    answered ones is the one that panicked, and gets the text.
  - `node_example`: `Example` gains `prelude`, the script Node requires first (the shim);
    `run_failing` is the run that must fail; each export has a JavaScript directory of its own,
    since the two tests run at once. The other two crates that include it say `prelude: None`.
  - The example has no `wasm-bindgen-futures`, which the plan does not list: its exports return
    a `Promise` over a few lines that poll the future on each turn of `setTimeout`, and a case
    fails after 30 s of waiting. The shim ends Node after 120 s with a worker still running.
  - Besides the step's cases: a worker lost after it was sent jobs, and the jobs behind a
    panicked one coming back to run here. From the review: a refused message (the shim's
    `postMessage` throws), whose jobs must run here all and in order, and a trap with no
    message (`unreachable` after another job of the message), whose text the page's panic
    must carry.
  - `jobs.messages` is recorded by `record_message_time` in `debug.rs`, beside
    `record_worldgen_time` and tested as it is; `app.rs` calls it from `begin_frame`, a function
    of its own because `redraw` was at clippy's line limit.
  - The four cases, headless Brave, development machine, medians of three runs each taken in
    turns, 4 workers, against step 2's (in its commit), work p95 / page mean / loaded: as is
    4.2 / 0.78 / 1.06 to 1.0 / 0.64 / 1.07 s; slowed 9.3 / 3.36 / 3.93 to 4.0 / 2.65 / 1.25 s;
    heavy 5.6 / 1.41 / 2.73 to 2.3 / 1.13 / 2.42 s; heavy and slowed 12.3 / 7.12 / 8.80 to 9.9 /
    4.58 / 3.01 s. Work p99: 6.4 to 2.4, 14.6 to 11.5, 8.7 to 4.6 and 22.7 to 22.4 ms.

## 6. feat(hive): show and switch the web's workers
- Status: done
- Changes: `hive` (`app.rs`, `panel.rs`, `debug.rs`, `benchmark.rs`), `sandbox` (`page.rs`:
  `workers=0`), README; ARCHITECTURE.md.
- Tests: the group is there on the web only; the toggle reaches the pool; `App::measure` takes
  `Benchmark::workers`.
- Benchmark: the table of "Done when", in the commit body, with the memory of a page with and
  without workers as the browser's task manager gives it.
- Decisions:
  - `JobSettings` has a module of its own, `client/jobs.rs`, as each group lives beside what it
    changes and `hive-jobs` does not know the panel. "On the web only" is `JobSettings::group(web)`,
    so that desktop tests both answers. The group goes after `audio`, before `save`.
  - It is not under `Tuning` nor in `settle`: it holds no `Setting`.
  - "The toggle reaches the pool" is tested through `JobSettings::apply`, which takes what tells
    the pool: `Jobs::set_workers` does nothing on native and has no getter, and the step does
    not change `hive-jobs`. The one line that passes it the pool is seen in a browser only.
  - `apply` runs every frame, after the panel and before the frame's jobs (`App::run_jobs`, a
    method of its own because `redraw` was at clippy's line limit), so a click acts in its frame.
  - `jobs.threads` is set at the start of every frame, on both platforms, also when 0: a
    report's average of 0 is then the proof that no worker took a job. A screenshot sets it too
    (the panel shows the desktop's threads, 8 on the development machine), with no group `jobs`.
    After a click on the switch the gauge follows in the next frame.
  - `BenchmarkRun` holds a `JobSettings`, not a `bool` (clippy allows three in a struct).
  - Any `workers` but `0` leaves the workers on. Desktop's benchmark says `true`, which does
    nothing there.
  - With `workers=0` or the switch off the workers are still made by the first portable job, and
    stay idle with their memory, as `set_workers` of step 5 says. A page's memory without
    workers is therefore to be taken with `--forbid-workers` or its policy, not with `workers=0`.
  - The table of "Done when", headless Brave, development machine, medians of three runs each
    taken in turns, `workers=0` to 4 workers, work p95 / page mean / loaded: as is 4.1 / 0.79 /
    1.10 to 0.9 / 0.64 / 1.02 s; slowed 9.5 / 3.52 / 4.02 to 4.2 / 2.83 / 1.28 s; heavy 5.8 /
    1.38 / 2.72 to 2.2 / 1.09 / 2.47 s; heavy and slowed 12.8 / 7.59 / 9.10 to 9.7 / 4.65 /
    3.20 s. Every target is met. Work p99: 6.4 to 2.6, 14.9 to 11.9, 8.6 to 4.5 and 23.0 to
    23.7 ms. `workers=0` is within 7 % of step 2's figures (in step 5's decisions).
  - `--forbid-workers`: `jobs.threads` 0, `loaded` 1.15 s. Desktop flight: mean 0.44 ms, 99th
    percentile 0.73 ms.
  - A page's memory was measured as its process's private bytes, as Windows tells them, not read
    from the browser's task manager as the step says: a script reads the first. Medians of three
    runs, 8.5 s after the start, without workers (`--forbid-workers`) and with them: 127 and
    241 MB as is, 159 and 346 MB heavy.
  - Brave tells each new profile a number of processors of its own making, against tracking: 4
    to 16 in 24 profiles of the development machine, which has 16. So some of the measured runs
    had 2 or 3 workers, not 4; a run's report says so in `jobs.threads`.
