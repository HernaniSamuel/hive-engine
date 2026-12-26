# Plan: M12b Modules on the web

Status: Approved
ADRs: 0037; builds on 0033, 0034, 0035, 0036
Implementer model: sonnet
Base: 869e1cd
Goal: The browser hosts the same module file as desktop, and reloads it.

You see:
`trunk -C examples/sandbox serve`, the game open in a browser. Save a change of
`examples/sandbox-game` (`FAST_FACTOR`, a texture): the open page takes it, with the
world, the player and the sliders where they were. Code that does not compile leaves the
game running, with the error in red in the panel's group `game`. The picture itself does
not change: agents check that the scenes `terrain` and `editing`, with and without
`--hosted`, look as before.

Done when:
- The cases of `hive-module` that hold on both platforms pass on wasmtime and in Node
  (V8, Chrome's engine), in `cargo test`.
- The sandbox's module plays the 300-tick script of M12a in Node, with a reload in the
  middle, and gives the same camera positions, sounds and save files as on wasmtime, bit
  for bit.
- `cargo test -p sandbox -- --ignored --nocapture node_times` (engine and module in
  release, in Node, on the terrain) prints a median `Runner::step` of at most 0.1 ms and a
  median `Runner::reload` of at most 5 ms (prototype: 0.013 and 1.1 ms), and the process's
  resident memory after a garbage collection at the 200th reload at most 20 MB above that
  at the 100th (a leaked instance has at least 1 MB; prototype: flat).
- From saving a file of the game to the changed build file being served: at most 4 s on
  the development machine, debug build, read by a Node script that asks every 50 ms
  (prototype: 2.2 to 2.4 s). With the page's look, that leaves 0.5 s of desktop's 5 s
  (M12a) for fetching and swapping, whose times the browser's console tells.
- `sh scripts/dist.sh web` gives a directory with the page, the program and
  `sandbox_game.wasm`, no build file, and no path of this machine.
- Manual, in a browser: what "You see" says; code that panics pauses the game, and mended
  code resumes it; a change of `examples/sandbox/src` reloads the page; a save made before
  M12b opens; sound, mouse and F work; `target/dist/web`, behind any static server, plays.

Out of scope:
- "Building" on the page's panel (ADR 0037 says why); a development server of our own.
- Several modules, limits on a module's time and memory: "Mods and entities".
- Games setting the engine's values: M12c. This milestone adds no value worth tuning.
- `--world`, `--save` and the like on the web: as today, only the terrain.
- Modules above 8 MiB in Chrome: "Mods and entities" (ADR 0037).
- Running the page in a browser in the gate: no browser on this machine can be driven.

Defaults taken without asking:
- The build file is read every 500 ms, about desktop's 250 to 500 ms to notice a save.
- A build with the same bytes as the last good one leaves the build file as it was, so
  nothing is swapped, unless an error went away with it (ADR 0037).
- The hook is a Node script, since the gate already needs Node 18.
- The module is compiled on the page's thread, as it is instantiated: V8 takes 2 ms for
  5.3 MB. Chrome's limit of 8 MiB is the same for both (ADR 0037).
- A module or build file that cannot be fetched while the page runs is tried again at the
  next look, silently.

## Design

**`hive-module`** (layer 0). `web.rs` becomes the browser's implementation, with the
names of `native.rs`, over `js-sys` and `wasm-bindgen`, without `unsafe` or a JavaScript
file. The interface stays, except that `Instance::imports` returns
`impl DerefMut<Target = I> + '_` instead of `&mut I`, and that `SUPPORTED`,
`ModuleError::Unsupported` and `hive::HOSTS_MODULES` go: every build hosts modules. On the
web an instance keeps its `Imports` in an `Rc<RefCell<..>>` shared with one closure per
import, dropped with it. No borrow of it is held while the module runs. Rules:

- The memory's `ArrayBuffer` is asked for again at each access: it is detached when the
  memory grows. Every range is checked against its length first.
- An import at fault records its `ModuleError` and throws. The first one recorded is the
  result of the call, whatever the module does: unlike a trap, a module could catch it.
  Until the call ends, further imports throw without running their operation.
- `Module.imports()` finds imports that are not offered, before instantiating.
- An exception with no recorded fault is `Trap` with its message (a trap, a stack
  overflow, a value of another type); from compiling it is `Invalid`, and from
  instantiating `Link`.

What JavaScript cannot tell, and the docs say:

| | wasmtime | web |
|---|---|---|
| an import asked for with another type | `Link`, at the start | `Trap` when called, or its arguments are converted; ranges are checked all the same |
| an export of another type | `MissingExport` | `MissingExport` for a wrong count of parameters or a result that is no number, else `Trap` |
| an import called by the start function | runs | `Link`: the memory is not known yet. Rust modules have no start function |

**`hive-platform`** (layer 3), new module and feature `fetch`, which `hive`'s `client`
turns on: `async fn bytes(url: &str) -> Result<Vec<u8>, FetchError>` (relative to the
page, cache mode `no-cache`, an error for a status that is not a success),
`async fn wait(Duration)` and `reload_page()`. On native `bytes` fails as unsupported,
`wait` returns at once and `reload_page` does nothing.

**`hive`** (layer 4), new `client/served.rs`:

```rust
/// The addresses of a game's module and of its build file (ADR 0037).
pub struct Served { pub module: String, pub build: String }
/// `run_module` for a page, which fetches the module and follows its builds.
pub fn run_served(served: Served, options: Options, config: Config) -> Result<(), RunError>;
```

It returns at once; later failures show in the page, as `run`'s do. On native it is
`RunError::Unsupported`, whose text stops naming benchmarks. New: `RunError::Fetch { url,
reason }`. It makes the channel, reads the build file, starts a task that follows it, then
fetches the module and calls `run_module`; the task sends `Failed` and `Ready`, and logs
how long fetching and compiling took. What to do about a text is decided by a type with
no browser in it (`Follower`): nothing, reload the page, show an error, or fetch the
module. Its rules besides ADR 0037's:

- An error already in the file as the page starts is shown at once.
- Bytes that do not begin with WebAssembly's magic number are a module that is not there
  yet (Trunk is replacing its directory): the same text is followed again at the next
  look. For the first module they are an error. Bytes that do begin with it and do not
  compile are `Failed`, once.
- When nobody receives the updates any more (the first module was not fetched, did not
  compile or did not start: the receiver is dropped), a changed text reloads the page, so
  that mended code starts.

**`examples/sandbox`** (layer 6). `main.rs` keeps the docs and picks one of two modules:
`desktop.rs`, all of today's code, and `page.rs`, which calls `run_served` with
`sandbox_game.wasm` and `sandbox_game.build`. `sandbox-game` becomes a dependency for
native only, so `page.rs` writes out what the web has today, a deliberate copy: the
options `world` = `terrain` and `opening` = `window`, and the save `terrain` of `sandbox`.
It is built for `any(target_arch = "wasm32", test)`, so that a native test compares the
copy with the originals. ADR 0037 allows this `cfg`; no engine crate gains any.

**`examples/sandbox/build-module.mjs`**, a `post_build` hook in `Trunk.toml`, where
`no_autoreload` is set. It builds `../sandbox-game` with cargo, as `rebuild.rs` does, in
Trunk's profile, with `--message-format=json-render-diagnostics` (the module's path on
stdout, the errors as text on stderr), and writes the module, without its `.debug_*`
sections, to `TRUNK_STAGING_DIR`. Versions are SHA-256 hashes, the page's of the staged
`index.html`, which names the program's files by their hashes. The error is trimmed as on desktop
(first error, 12 lines), all of it being in the terminal. With no earlier module in
`TRUNK_DIST_DIR` to keep, a failed build fails the hook. With `SANDBOX_DIST=1`, which
`dist.sh` sets, any failure does, and no build file is written.

ARCHITECTURE.md: the crate map's `hive-module` line; "Native and web" (the launcher);
contract 6 (`run_served`, the web); "Hot reload"; "Where to start reading".

Larger scales, dimensions and moving structures: nothing here fixes a coordinate or
assumes one world; the bytes are ADR 0033's.

Dependencies:
- `js-sys`, `wasm-bindgen`: in the workspace already, now also of `hive-module`, for
  `wasm32` only (`wasm-bindgen` also of the examples that Node runs, dev only).
- `web-sys`: more features, for `fetch` and the reload (`Location`, `Request`,
  `RequestCache`, `RequestInit`, `Response`).
- `wasm-bindgen-cli-support` `=0.2.130`, new, dev only and native only: makes the
  JavaScript that Node runs, with no tool to install. Its version must be `wasm-bindgen`'s. Builds with Rust
  1.95, 35 s the first time. Approved by the owner.
- `wat` 1, dev only: the shared cases' text to bytes, on both platforms. Already in
  `Cargo.lock`, through wasmtime's feature `wat`.

## 1. feat(module): run modules in the browser
- Status: done
- Changes: `hive-module` (`web.rs`, `imports`, the docs); `hive` and its docs without
  `HOSTS_MODULES`; the sandbox's launcher asks `cfg!(target_arch = "wasm32")` instead
  until step 4, and still links the game on the web; its docs and ARCHITECTURE.md where
  they say that the web hosts no module; `check.sh`'s `clippy-wasm` also takes the new
  example. README.md and the gate's paragraph in CLAUDE.md say that `cargo test` needs
  Node too (the owner approves that line of CLAUDE.md with this plan).
- Tests: the cases of `tests/modules.rs` that hold on both platforms move to
  `tests/cases/mod.rs`, run by that file on wasmtime and by a `wasm32` example in Node; a
  native test builds the example, makes its JavaScript and runs it, through a helper file
  step 2 shares. It fails unless the last line Node prints is the example's own, with the
  number of cases run, so a run that ends early does not pass. Added: a module that
  catches an import's exception still faults. The three rows of the table are tested on
  each platform.
- Decisions:
  - A stack overflow inside an import is recovered from, which the design does not foresee.
    The exception goes through the engine's frames, so the `RefCell` borrow is never given
    back and the next access panicked (seen in Node with an endless recursion that calls an
    import). After each export, `Instance::recover` finds such a borrow, drops the closures
    and makes the cell again from its contents: the imports are kept, the call is a `Trap`,
    and the module can no longer reach them. In safe Rust, with no guess of stack depth.
    What stays: the operation cut short may be half done, and the engine's own stack in
    linear memory is not rewound. The instance holds its state in an `Option` for this.
  - From the review: V8 lets no module catch a stack overflow (seen with `catch_all`, for
    one starting in a JavaScript frame and one in wasm), so there the `Trap` after a caught
    one, and the import that finds the state borrowed, are not reached by overflowing.
    Both stay, as other engines may let it be caught. Their case leaves an operation with
    `wasm_bindgen::throw_str`, which loses the borrow the same way, can be caught and does
    not depend on the stack's size.
  - What both implementations must do alike moved to `lib.rs`: the names `hive`, `memory`
    and `hive_buffer`, `range`, and `operate` (the room for the reply, the operation, the
    length of what it replied), so that the faults cannot drift apart.
  - A web import copies the request into a `Vec` of the instance's: the operation takes a
    slice, and JavaScript's memory cannot be borrowed as one.
  - A result that is any number is taken as a `u32` through `i64`, so a negative `i32`
    gives back its 32 bits. A float result cannot be told from an integer one.
  - The shared cases are listed once, by the macros `for_each_case` and `for_each_web_case`,
    so that no platform can leave one out and the native test knows how many Node must run.
  - The catching case uses `try`/`catch_all` of the first exception proposal: V8 runs it
    without a flag on Node 18 and later, unlike `try_table` on Node 22. It is web only,
    since wasmtime gives a module no way to catch an import's error.
  - Two shared cases beyond those moved: an import over memory grown during the call (the
    view of the memory must be new) and the stack overflow.
  - The helper is `scripts/node_example.rs`, included by path: step 2's caller is in
    another layer and no crate should own it. It builds into `CARGO_TARGET_TMPDIR/node`, so
    that the module's path is known without reading cargo's metadata (no new dependency);
    the first run therefore builds the `wasm32` dependencies again, about 2 minutes.
  - `wat` is asked for as `1.264.0`, the version wasmtime already locks, and replaces the
    dev dependency on wasmtime's feature `wat`.

## 2. test(sandbox): play the module in Node as on desktop
- Status: done
- Changes: the script of `hosted_tests.rs` moves to a file shared with a `wasm32` example
  of `sandbox-game`, which runs it on `hive` without `client`; `clippy-wasm` takes it.
- Tests: the script with a reload in the middle, in Node and on wasmtime, compared bit for
  bit (second "Done when"). The engine's own math must agree too: a difference is a
  finding for the owner, not a reason for a tolerance. An ignored test, `node_times`, runs
  the third "Done when" in under a minute and prints its numbers.
- Decisions:
  - The shared script is in `examples/sandbox-game/tests/script`, included by path: `mod.rs`
    (the script) for the linked and hosted test and the example, `transcript.rs` (the reload,
    the save and the text compared) for the example and the Node test. A `tests/` directory
    with no file of its own is no test target, as `hive-module`'s cases.
  - Both Node tests are in the launcher's `hosted_tests.rs`: "Done when" runs `node_times`
    with `-p sandbox`, and `built_module` is there. So `wasm-bindgen-cli-support` is a native
    dev dependency of `sandbox`, and `sandbox-game` has `wasm-bindgen` for `wasm32` only.
  - `play` takes a closure that runs each tick, which is where the linked test only steps,
    the comparison reloads and `node_times` times the step. Sounds carry their tick now.
  - The reload is before tick 150, the middle. It forgets the held W and D, so from there
    the player stands until S at 230; the same on both sides, and no second script.
  - Compared as text, every float as its bits: cameras, sounds, and each file of the save
    taken at the end, whole, in hex. The test also asks that the script made sounds, saved
    an edit and kept the player where it was across the reload, so equal and empty, or equal
    and restarted, do not pass.
  - Node and wasmtime are given the same file, `sandbox_game.wasm` as `rebuild.rs` builds
    it; only the engine's side differs. No difference was found.
  - `scripts/node_example.rs` takes an `Example` (export, profile, files passed as bytes)
    and runs Node with `--expose-gc`. The example's build keeps its own target directory, or
    its `sandbox-game` library, built without `module`, would write over the module.
  - `node_times` asserts the limits of "Done when" besides printing: in the example, which
    has the numbers. The step is timed over the script's 300 ticks, and each of 200 reloads
    is followed by a tick. It reads `performance.now` and `process.memoryUsage` through
    `wasm-bindgen`, so no new dependency.
  - Garbage is collected twice before each reading of the memory: with once, the growth
    from the 100th to the 200th reload read +15 to +17 MB, a sawtooth of V8's (flat from
    the 100th to the 1000th, sampled every 50); with twice, +0.3 to +1.0 MB.
  - The example has a `cfg(target_arch = "wasm32")`, test only, as `hive-module`'s
    `wasm_cases`: it is empty on native, where there is no Node to run it in.
  - Measured (Windows, Node 22.19, release): step 0.012 ms, reload 0.77 ms.

## 3. feat(hive): play a module the page fetches
- Status: done
- Changes: `hive-platform` (`fetch`), `hive` (`client/served.rs`, `RunError`), their docs,
  ARCHITECTURE.md's contract 6.
- Tests: `Follower`, natively: each kind of change, the same text twice, an error then the
  same module again (fetched and swapped), text that is not a build file (a page's HTML),
  no build file in one look and in two, a module not there yet, one that does not
  compile, nobody receiving. `run_served` on native is `Unsupported`.
- Decisions:
  - `Follower` owns the channel's sender and returns what its caller is to do (wait,
    fetch, reload, stop): a failed send is the only way to learn that nobody receives, so
    it is seen where it happens. The page reloads at that send, without waiting for a
    further change, so that the save that mends the code starts it.
  - A text is marked as acted on when its module arrives (`take`), not when it is asked
    for, so that a module not there yet is followed again with no other state.
  - The first build file read is where the page started: it gives the page's version, and
    only its error is acted on, even if it is read at the second look. The module is
    fetched after it, so it is at least as new.
  - A changed text with an error fetches nothing, as ADR 0037 says, also if the module's
    version changed with it; the module is taken when the error goes. So the engine reads
    no module version, only the text.
  - A build file needs its first three lines; text cut before them is no build file, as
    bytes that are not UTF-8 are not.
  - `Follower` stays in `served.rs` with the loop, small enough for one file; its tests are
    in `served/tests.rs`. They use an empty module (magic number and version), which the
    runtime accepts, so they need no `wat`.
  - A first module that begins as one and does not compile is `RunError::Module`, as one
    that does not instantiate.
  - `RunError::Unsupported` now says "this is not supported on this platform": two
    functions return it, on opposite platforms.
  - `fetch::wait` never completes where no timer can be set, which ends the follow loop;
    completing at once would make it spin.

## 4. feat(sandbox): take new builds of the game in the open page
- Status: done
- Changes: the launcher's split, `build-module.mjs`, `Trunk.toml`, `scripts/dist.sh`,
  README.md, ARCHITECTURE.md ("Native and web", "Hot reload", "Where to start reading").
- Tests: `page.rs`'s options and save are those of `desktop.rs`'s terrain; the hook, run
  by Node on a scratch game as `rebuild.rs`'s tests do: a build, a failed one that keeps
  the old module, a failed one with none, and `SANDBOX_DIST`, each comparing the build
  file line by line with ADR 0037's format; the module written has no `.debug_*` section
  and compiles. By hand: `trunk serve` measured from save to served, and `dist.sh web`.
- Decisions:
  - `desktop.rs` takes `rebuild.rs`, `hosted_tests.rs` and `hook_tests.rs` as its modules by
    `#[path]`, so the files stay where they were and `main.rs` holds the launcher's one
    `cfg`.
  - The desktop's `main` became `desktop::run`; `parse_window`, `window` and `UsageError`
    are `pub(crate)`, for the test of `page.rs`, which compares the page's options and
    whole `Config` with what an empty command line gives. It also asks that `page::run` is
    `Unsupported` on desktop, which keeps it used in that build.
  - The hook finds the game at `TRUNK_SOURCE_DIR/../sandbox-game`, so a test names a game
    of its own by what Trunk tells it, with no copy of the script.
  - The hook takes `\\?\` off that directory. Trunk gives it on Windows, and cargo run under
    it takes the same sources for others: it built `hive-api` again in some builds (saves
    took up to 4.9 s) and named an error's file from the root of the disk. A test builds
    with the plain name, then with Trunk's, and asks that nothing is built the second time.
  - No code compares builds: the build file is a function of the page, the module and the
    error, so the same ones give the same text, and one after an error differs from it.
  - A build file without an error ends after the module's version's newline; an error's
    lines each end with one.
  - With `SANDBOX_DIST=1` a build that succeeds writes no build file either.
  - A failure that is not cargo's (it does not run, or built no module) is treated as a
    failed build, its one line as the error.
  - The sections are walked in the script, without a dependency: each custom section named
    `.debug_*` is dropped and every other byte is kept, the `name` section among them.
  - The hook's tests are in `hook_tests.rs`, on the scratch game of `rebuild.rs`'s tests
    (`Scratch`, `SCRATCH_MANIFEST`); Node computes the SHA-256 they compare with, as Rust
    would need a new dependency.
  - From the review: the cap of 12 lines is tested with a `compile_error!` of 20, and the
    failure that is not cargo's with `CARGO` naming a file that is not there, since the
    script's trimming is its own and `rebuild.rs`'s tests do not reach it.
  - Measured (Windows, Trunk 0.22.2, debug, a Node script asking every 50 ms): from saving
    `FAST_FACTOR` to the build file served, 2.4 to 2.6 s, 1.9 s for a build that fails;
    the page's version did not change, and going back to the first source gave the first
    build file again. A change of `examples/sandbox/src` changed the page's version, in
    6 to 9 s. `dist.sh web`: the module has 474 KB, with no build file and no path of this
    machine.
