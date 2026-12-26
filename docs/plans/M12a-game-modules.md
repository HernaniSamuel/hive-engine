# Plan: M12a Game modules

Status: Approved
ADRs: 0033, 0034, 0035, 0036
Implementer model: sonnet
Base: 3050632390ff8f387fd336a8660bbc0c34590ab4
Goal: the sandbox's game logic runs as a WebAssembly module the engine hosts, on desktop, and a change to its code reaches the open game.

You see:
- `cargo run -p sandbox` builds the game's module, then opens the window. Change `FAST_FACTOR` (E while flying) or the texture a block declares in `examples/sandbox-game/src/`, save: in a few seconds the open game has it, with the world and the player where they were.
- Save code that does not compile, or that panics in `tick`: the panel's group `game` says so in red; fix it and the game goes on.
- Agents check the scenes `terrain` and `editing` with `--hosted` (the same pictures as without) and the new scene `reload` (the panel with a failed build).

Done when:
- A test plays the same 300 ticks (walking, jumping, breaking, placing, a slider) linked and hosted: the same blocks everywhere the player reached, positions within 1 mm, the same sounds in the same order.
- Tests cover a reload that adds, removes, reorders and changes blocks and textures: ids kept by name, chunks unchanged, removed blocks magenta, and terrain not generated again (`worldgen.chunks` stays 0).
- Tests cover a module that is not WebAssembly, lacks an import, has another ABI number, sends bad lengths or ids, or panics in each entry point. None panics the engine, and an open game keeps its world.
- Benchmarks, in release: a hosted tick with 10 calls to the engine takes at most 20 µs more than the linked one, and a hosted `present` with one cube at most 10 µs more.
- From saving a file of the game to playing it: at most 5 s on the development machine. The swap itself holds one frame for at most 50 ms on the terrain. Both are logged at each reload.
- `sh scripts/dist.sh` gives a native build that runs with no source tree and names no directory of this machine, and a web build that still works.
- Manual: the owner changes the game while playing, breaks it on purpose, fixes it, then closes and reopens the window over the same save.

Out of scope:
- Modules in the browser, and their reload: M12b. The web keeps the linked game.
- Games setting the engine's values: M12c, as new imports, which leave the ABI's number alone (ADR 0033).
- Log messages from a game: M12b. A panic's message and place do reach the log.
- Limits on a module's time and memory, several modules at once, support for old ABI versions: modding beyond M12.
- Stages of world generation declared by games: after M12, as the roadmap says.
- Calls that read many blocks: when a game needs one.

Defaults taken without asking:
- `Config::hot_reload` does not decide module reloads: the launcher does, by sending updates or not.
- Outside `cargo run`, the launcher loads `sandbox_game.wasm` from beside the program, and says so if it is missing. The module is not embedded.
- The launcher builds one module at a time; a file saved during a build starts another after it.
- The module is built in the launcher's profile.
- If the first build fails, the launcher prints cargo's errors and ends with no window; it never plays an older module.
- Closing the window while the game is paused by a fault saves nothing (ADR 0036).
- Sounds already playing finish; sounds asked for and not yet taken are dropped.
- `--record` and `--benchmark` stay linked: a recording is written to a file, which a module cannot do.

## Design

**Crates.** `hive-api` (boundary, glam only) and `hive-module` (layer 0, wasmtime on native) are new. `examples/sandbox-game` (layer 5) is the game; `examples/sandbox` becomes its launcher (layer 6). `layers.rs`, the crate map and the `headless` gate change with them: the headless `hive` gains `hive-api` and `hive-module`.

**`hive-api`.** The types games use move here from `hive`. `BlockId`, `TextureId`, `BlockTextures`, `WorldPos`, `ChunkPos`, `LocalPos`, `Ray`, `RayHit`, `BoxMove`, `Moved`, `MoveStart`, `WorldGenDef` and `TerrainDef` are defined here again, and `hive` converts them. Every id (`ActionId`, `ParamId` and `SoundId` too) can be made from any number, since the engine checks each one it is given. `hive` goes on re-exporting everything, so launchers and tests keep their paths.

```rust
pub trait Host {               // the operations of the API; `World` calls them
    fn block(&self, pos: WorldPos) -> BlockId;
    fn set_blocks(&mut self, edits: &[(WorldPos, BlockId)]) -> Result<(), EditError>;
    fn is_loaded(&self, pos: WorldPos) -> bool;
    fn raycast(&self, ray: &Ray) -> Option<RayHit>;
    fn move_box(&mut self, request: &BoxMove) -> Moved;
    fn stream(&mut self, def: &WorldGenDef, area: &StreamArea) -> Result<(), StreamError>;
    fn play_sound(&mut self, play: &SoundPlay) -> Result<(), PlayError>;
}
pub struct World<'a>(&'a mut dyn Host);   // the methods of today's `hive::World`
pub struct Options(..);                   // (name, text) pairs from the launcher
pub fn dispatch(op: Op, request: &[u8], host: &mut dyn Host, reply: &mut Vec<u8>) -> Result<(), WireError>;
hive_api::module!(create);                // exports; `fn create(&Options) -> impl Game`
```

`Setup` becomes plain data: it checks each declaration, gives the ids (blocks and textures by the names it was started with, ADR 0036) and holds the result, `Declarations`. A module sends that as the reply of `hive_init`; the engine checks it again by declaring it all in a `Setup` of its own, whose error refuses the module. The `Game` trait does not change. `wire` holds the encoding of every type, both ways, beside its tests (`TextureDef::path` is left out and comes back as `None`, ADR 0033); `Op` numbers the imports inside Rust only. The code of the module's side is compiled only for `wasm32`; its only `unsafe` is calling the imports. A panic hook sends the message through the import `hive.panic`.

`module!` is used under the feature `module` of the game's crate. Without it, the linked web build would export the entry points and ask the page for the module `hive`.

**`hive-module`.** Bytes only, and `SUPPORTED`, false on the web until M12b:

```rust
impl Module { pub fn compile(wasm: &[u8]) -> Result<Module, ModuleError>; }  // Send: compiled off the main thread
pub trait Imports: 'static { fn call(&mut self, import: usize, request: &[u8], reply: &mut Vec<u8>) -> Result<(), String>; }
impl<I: Imports> Instance<I> {
    pub fn new(module: &Module, names: &'static [&'static str], imports: I) -> Result<Self, ModuleError>;
    pub fn call(&mut self, export: &str, request: &[u8], reply: &mut Vec<u8>) -> Result<(), ModuleError>;
    pub fn imports(&mut self) -> &mut I;
}
```

**`hive`.** Today's `hive::World` becomes `WorldState`, which implements `Host`; `Runner::world()` returns it. `Runner<P: Program>` runs a sealed trait `Program`, implemented for every `Game` (linked) and for `ModuleGame` (hosted), whose calls may fail with a `GameFault`. For a hosted tick the boxed `WorldState` moves into the instance's imports and back, also after a fault, so no `unsafe` and no copy. `present` takes `&self`, so the instance is in a `RefCell`; nothing calls it twice at once.

- `Runner::reload(module) -> Result<(), ReloadError>` does ADR 0036 between ticks. It has two halves, so that the client can decode the new textures and sounds between them and refuse the module if one is bad. The second half cannot fail.
- `Runner::fault()` says why a game is paused. `frame` then runs no tick, `present` keeps the last picture and `save` gives no files.
- `ModuleGame::new(&Module, Options) -> Result<ModuleGame, ModuleError>` starts one instance; it reuses its request and reply buffers, `present` running every frame. `hive` re-exports `Module`, `ModuleError`, `Options` and `SUPPORTED` (as `HOSTS_MODULES`), all a launcher needs.
- `WorldState` gets the new registry (as does the streaming, for its jobs), and a number that grows with it. When it grew, `ChunkCache` makes its `BlockTable` again. If the properties of an id it already had differ, it also queues every mesh again, nearest first as for a new terrain, and drawing goes on with the old meshes, whose texture layers have not moved. Mesh jobs carry the number, and a result with an old one is thrown away and queued again.
- `hive::run_module(game: ModuleGame, updates: Receiver<ModuleUpdate>, config)` is `run` for a module. `ModuleUpdate` is `Building`, `Ready(Module)` or `Failed(String)`; the app takes updates at the start of a frame. The panel's group `game` shows the last one, or the fault, and the group `save` then says that nothing is being saved. An error of the first module is a `RunError`, before any window. `screenshot` accepts any `Program`, and `Screenshot::game_status` draws the group with a given line.

**Launcher.** `rebuild.rs` runs `cargo build -p sandbox-game --features module --target wasm32-unknown-unknown` into the target directory the program itself is in. It does so when `CARGO_MANIFEST_DIR` is set at run time, as `cargo run` does (checked, as is building while the program is open), so no path is compiled in. A thread looks every 250 ms at the times and sizes of the files in the game's `src/`, `assets/` and `Cargo.toml`, waits for one look without change, builds, compiles the module and sends the update. The world and the start of the game reach the module as options. The launcher has no `cfg`: where `HOSTS_MODULES` is false it runs the linked game.

**Later.** Larger scales, dimensions: ADR 0033. The recorder can keep the module's file with a session, which is then exactly the game it was recorded with.

Dependencies: `wasmtime` 48.0.12, no default features, `runtime`, `cranelift`, `std`, `parallel-compilation`; not built for `wasm32`; ADR 0034. `hive-api` uses `glam`, already in the workspace.

## 1. feat(api): add the Game API crate
- Status: done
- Changes: `crates/hive-api` with the types that need no engine crate, moved from `hive`, which re-exports them: `input.rs`, `param.rs`, `frame.rs`, `sound.rs` (not the queue of requests), `TickRate`, `RestoreError`, `ActionDef`, `TextureDef`, `texture!` and `sound!`; `layers.rs`, the `headless` gate, ARCHITECTURE.md.
- Tests: those of the moved types move along; the layer test knows the crate.
- Decisions:
  - `hive-api` keeps the file names of `hive` (`input`, `param`, `frame`, `sound`, `setup`, `game`), so step 2 adds `Setup` and `Game` to the files their types are already in; `TickRate` has its own `tick_rate.rs`, `FixedClock` staying in `hive`. The first three moved with `git mv`.
  - `ActionId::new`, `ParamId::new` and `SoundId::new` became public now rather than in step 2: `hive` numbers ids from another crate, and the Design lets an id be made from any number.
  - So `ParamChanges::get` and `set` take an id of 32 or above as naming no parameter (`None`, ignored) instead of overflowing the mask's shift; `ParamId::new` lost its `debug_assert`. `ActionSet` needs nothing: every `u8` is one of its bits.
  - `InputCollector::set_param` still panics on an id it was not built with, as documented: it is a tool's call, not one a game makes.
  - `ParamChanges::set`, `MAX_ACTIONS`, `MAX_PARAMS` and `MAX_SOUNDS` are public in `hive-api`, for the collector and `Setup` in `hive`; `hive` does not re-export the constants, so its API gains only the id constructors and `ParamChanges::set`.
  - `ParamDef::clamp`, used only by the collector, was inlined there rather than made part of the public API.
  - `SoundRequests` stays in `hive`'s `sound.rs` with its tests; `MAX_REQUESTS` and the volume and pitch limits stay with it, since the engine applies them.
  - `hive-api` has the `math` re-export of glam (ADR 0035), and `hive::math` is that one.
  - Doc links of the moved types to items still in `hive` (`Setup`, `Game`, `World`, `Simulation`, `Ray`, `InputCollector`) became plain code text, since `hive-api` cannot resolve them; those that move in step 2 can be linked again.
  - `layers.rs` already had `hive-api` as the boundary; it now also asserts that the workspace has the crate, and that `hive` and a game may depend on it.

## 2. refactor(hive): put the world behind the api's host trait
- Status: done
- Changes: `Game`, `Setup`, `SetupError`, `BlockDef`, `Host`, `World` with its errors, `StreamArea`, and the coordinate, block, physics and terrain types in `hive-api`; `WorldState` and the conversions in `hive`; `BlockRegistry` gives an id from a checked number.
- Tests: the existing ones, unchanged except for names; conversions at the ends of `i64`; an id the game made up is refused by every operation.
- Decisions:
  - `hive-api` got `block`, `coords`, `physics`, `terrain` and `world` modules; `Game` joined `game.rs` and `Setup` joined `setup.rs`, as step 1 foresaw. `hive`'s `setup.rs` and `game.rs` are gone.
  - The API's types are what a game could do with the engine's before (`ChunkPos`, `LocalPos` and their splits included), except `WorldGenDef::clamped`: the ranges are `hive-worldgen`'s, which clamps when a terrain is streamed; the API's field docs state them, without the clamping code.
  - `Declarations` has public fields and `Setup::into_declarations`; `Setup::new` became public, since `hive` calls it from another crate. `hive` does not re-export `Declarations`.
  - `Setup` checks names and limits itself, with its own copy of the name rule and of the texture limit (256), keeping sets of the block and texture names so that 65 535 blocks do not compare each with all before it. A test of `hive` holds the rule and the limit to `hive-world`'s.
  - `hive` builds the registry from the declarations (`convert::registry`), which refuses with a `SetupError` rather than panics what `Setup` would have refused, since `Declarations` can be written by hand. `add_saved_blocks` moved there with it, onto `RegistryBuilder`.
  - The conversions are functions in `crates/hive/src/convert.rs`: `hive` owns neither type of a pair, so there can be no `From`.
  - `BlockRegistry::id_at` is the checked number-to-id. Textures need none in `hive-world`: the builder keeps the ids `register_texture` gave and indexes them.
  - The check for unknown blocks of a stream moved from `Streaming::request` to the conversion before it, still ahead of the radius check. `MAX_STREAM_RADIUS` is public in `hive-api`, so that the check and `StreamError`'s message share one number.
  - `WorldState`'s inherent methods take the API's types and `impl Host` delegates to them: `block`, `is_loaded` and `raycast` are public, so `Runner::world()` needs no trait in scope; the writing ones are `pub(crate)`, and `set_block` exists only for tests.
  - `set_blocks` converts into a buffer the `WorldState` keeps, checking as it goes, so a write allocates nothing after the first and the first wrong entry still gives the error. Contacts of moved boxes stay engine positions, converted by the debug view.
  - `hive` re-exports `Host` as well, for whoever implements it or calls it on `WorldState`.
  - Test games of the client that looked a block up through the engine's registry inside `tick` now use `BlockId::new(1)`: a game has no registry.

## 3. refactor(sandbox): split the game from its launcher
- Status: done
- Changes: `examples/sandbox-game` with everything but the command line, scenes and files; `Options`; layer 6 in `layers.rs` and the crate map; `Trunk` and `dist.sh` still build `sandbox`.
- Tests: the game's move with it, with `hive` as a dev-dependency; a game that depends on `hive` outside its tests, or on another game, fails the layer test. Screenshots before and after are equal.
- Decisions:
  - The game is `examples/sandbox-game/src/lib.rs` (the old `main.rs`) with the modules and `assets/` moved by `git mv`; the launcher is a new single-file `main.rs`, the command line, scenes and files being small enough for one.
  - `Options` is in `hive-api`'s `options.rs` (`new`, `with`, `get`): pairs in a `Vec`, a name given again replacing its text, so a name has one meaning. `hive` re-exports it now.
  - The game's options are `world` and `opening` (`view`, `window`, `editing`, `mountains`, `collision`). The names live in the game, which gives a typed writer, `options(WorldKind, Opening)`, beside `create(&Options)`, so launcher and game cannot spell them differently. A missing or unknown value takes the default (terrain, `view`), since `create` returns a game and no error.
  - The benchmark and the recording are not options, not being text: the linked launcher calls the public `benchmarking` and `recording_into`. `WorldKind`, `Opening`, `Sandbox`, `Flight`, `Recording` and `HOLD_TICKS` are the rest of the game's public API.
  - `Recording` became a type of its own with `file(rate)`, the bytes and number of poses, so that the game touches no file and `Pose` stays private; the launcher's `write_recording` writes them.
  - `Flight::len` became `ticks`, being public now (a public `len` asks for an `is_empty` that could never be true).
  - `save_name` and the game's name `sandbox` moved to the launcher, with their test: `SaveName` is the engine's, not the API's, and saves are files.
  - The layer test's dependencies carry `dev_only`, true if every listing of the dependency is a dev one (a build dependency is not). `GameUsesEngineCrate` became `UsesEngineCrate`, for games and launchers; `hive` outside a game's tests is `GameUsesHiveOutsideTests`.
  - The game's dev-dependency on `hive` has no default features: its tests need no window. GPU tests of the scenes stay in the launcher, which owns the scenes; their cameras now come from `present` of the scene's game, not from the game's private constants. Tests of private state went with the game (the collision body, who starts landing, the benchmark's start).
  - Screenshots: the scenes without the panel are byte-equal to before; in `panel`, `streaming`, `sound` and `saving` only the panel's measured times differ, as they do between two runs of one build.

## 4. feat(api): encode what crosses the module boundary
- Status: done
- Changes: `wire`, `Op`, `dispatch`, the ABI number.
- Tests: every type there and back; every truncation and a set of corrupted bytes give an error, never a panic; a game played through `dispatch` natively matches the linked one, a refused id or a ray that is not finite included; the bytes of one value of each type are written out in the test, so a change of encoding without a new number is seen.
- Decisions:
  - The ABI's number is `hive_api::wire::ABI`, 1. `wire` is a public module (a trait `Wire` with `encode`, `read` and `decode`, a `Reader` with no public method, so an implementation elsewhere can only compose the API's, which was not worth sealing the trait against, and `WireError`; from the review), since `hive` encodes the requests of the exports; `Op` and `dispatch` are at the root, in `dispatch.rs`.
  - The format: little-endian, fields in declaration order, `f32` by its bits, one byte (0 or 1) for `bool`, `Option` and `Result`, one byte for a variant, a `u32` count before strings, lists and files. A `ParamChanges` is its mask and then the values it names only, over `MAX_PARAMS` ids, with a compile-time assert that they fit the `u32` mask (from the review). A `Button` is its position in a table, so a new button goes at the end: a macro makes the table and an exhaustive `match` from one list, so a variant left out does not compile, and a test holds the order to that of the variants (from the review). Structs go through a macro that destructures them, so a new field does not compile until it is encoded.
  - Decoding checks form only (tags, UTF-8, a `TickRate` in range, no bytes left over); ids and odd numbers are for whoever takes the value. A count above the bytes left is refused at once, and a list reserves at most 1024 items before reading them. A `Loudness` outside 0 to 1 is clamped by its constructor, not refused.
  - The state of a game crosses as it is: the reply of `save` and the request of `restore` are its bytes, with no count; the reply of `restore` is `Result<(), RestoreError>`, and that of `init` is `Result<Declarations, SetupError>`, so `SetupError` is encoded too, for a module's `init` to fail as a linked one does.
  - `Op` holds the seven methods of `Host` only; `hive.panic` answers no `Host` method and is left to step 6, which names the imports. `Op::name` and `Op::max_reply` (ADR 0033: a smaller capacity is a fault, found before the operation runs) are here, beside the replies they describe; `dispatch` empties the reply and calls nothing when the request does not decode.
  - The module's side of `Host` (`remote.rs`, `Remote` over a function that carries the bytes) is in this step, since playing through `dispatch` needs it, but is built under `cfg(test)` alone: step 6 widens that to `wasm32`, where the function calls the imports.
  - The game played both ways is in `hive-api`, against a small `Host` of the test with the engine's refusals, rather than in `hive` against `WorldState`, which would need the module's side to be public; `hive`'s hosted tests of steps 6 and 9 run the real engine. The exports' messages cross in it too, though their handlers are step 6's.

## 5. feat(module): run WebAssembly modules
- Status: done
- Changes: `crates/hive-module` over wasmtime; `Unsupported` on `wasm32`; the crate map and the rule on platform code in ARCHITECTURE.md.
- Tests: with small modules written in the text format (wasmtime's feature `wat`, dev only): bytes both ways, memory that grows during a call, a missing import named, a trap, bad pointers and lengths, not WebAssembly.
- Decisions:
  - `Imports` has a second method, `max_reply(import)`, which the Design's trait lacks: ADR 0033 wants too small a capacity found before the operation runs, and `hive-module` knows only names and bytes, so the largest reply has to come from whoever answers. `hive` will give `Op::max_reply` (0 for `panic`). A reply longer than that is a fault (`Import`) rather than a write past the module's room. Accepted by the owner.
  - `Instance::number(export)` calls a `() -> u32` export, which the Design's three methods could not: `hive_abi` is one. Comparing it with `wire::ABI` is `hive`'s, `hive-module` knowing no number. Accepted by the owner.
  - Both ranges of an import (the request, and the reply's whole capacity) are checked against the memory before the operation runs, as the capacity is. The request is read in place, without a copy, and the reply goes through a buffer the instance keeps.
  - `ModuleError` says which kind of fault it was (`Unsupported`, `Invalid`, `MissingImport`, `Link`, `MissingExport`, `Trap`, `OutOfBounds`, `SmallReply`, `Import`), so tests and the panel need not read messages; the runtime's own error is kept as text, its type not leaving the crate. An export of another type counts as missing.
  - `new` refuses an import that is not offered before instantiating, to name it (the runtime's message is not ours to hold to), one from another module than `hive` or not a function included; a wrong signature is `Link`. It also requires `memory` and `hive_buffer`, so a module without them never starts.
  - `Module::compile` takes what `wasmtime::Module::new` takes: the binary format alone, except where the `wat` feature is on, which only the crate's tests ask for. So the tests need no `wat` dependency of their own.
  - Each `Module` has an `Engine` of its own, with the default configuration: no global state, and compiling is rare. An instance stays usable after an error; dropping it on a fault is the caller's choice.
  - On `wasm32` both types hold an `Infallible`, so the web build has the same names and signatures and no code that could run. `wasmtime` and its `wat` dev feature are target dependencies.
  - The `headless` gate and `hive`'s manifest are left to step 6, where `hive` starts to depend on the crate; the layer table and crate map have it now.

## 6. feat(hive): host a game module
- Status: done
- Changes: `module!` and the module's side in `hive-api`; `Program`, `ModuleGame`, `GameFault` in `hive`; the state taken every second of ticks; an example `module_fixture` of `hive-api` (as `wasm_fingerprint` is), whose options choose what it declares and where it panics; clippy for it on `wasm32` in the gate; the benchmarks of a tick and of `present`; contract 6 in ARCHITECTURE.md.
- Tests: `hive`'s build the fixture with cargo once and run it: each entry point, each fault (one in the first tick too), the world back after a fault, save and open over a hosted game.
- Decisions:
  - The module's side is `hive-api`'s `guest.rs` (public for the macro, `doc(hidden)`, `wasm32` only): the exports' handlers, the eight imports and the panic hook, over `Remote`. The game, the shared buffer and the `Remote` are thread-locals, a module having one thread. The hook is set in `hive_init`, before `create`.
  - `module!` expands in a `const` block, so its names meet none of the game's. It boxes the game as `Box<dyn Game>`, because `create`'s `impl Game` captures the lifetime of `&Options` and so fits no `fn(&Options) -> G`. Outside `wasm32` it only checks `create`'s type, which also keeps it used. `#[unsafe(no_mangle)]` is `unsafe` the Design does not name besides the imports' calls; none of it runs under Miri, being `wasm32` only.
  - The exports' messages are those step 4's test crossed: `hive_init` takes `(Options, TickRate)` and replies `Result<Declarations, SetupError>`, a tick replies nothing, `present` a whole `Frame`. `hive.panic` (`PANIC_IMPORT`) carries the message as UTF-8 with no count and has no reply; the engine reads it lossily, the module being at fault already.
  - `Program` is sealed by a supertrait `Run` in the private `program.rs`, so its methods are not API. Its associated `StartError` is `SetupError` for a linked game, so `Runner::new` and `Simulation::new` keep their type for every caller, and `GameFault` for a hosted one. `OpenError` got `Fault`, and `From` both.
  - `GameFault` is `Abi`, `Module`, `Panic`, `Reply` (its error as text) and `Setup`, the last so that a hosted start has one error type. A panic replaces the trap it ends in. The ABI's number is compared as the game starts, not in `ModuleGame::new`, whose error is `ModuleError`.
  - The engine's operations are answered during `hive_tick` only, and refused elsewhere as an import's fault: `present` and `init` have no world.
  - `Home` holds the boxed `WorldState` and derefs to it, `None` only inside a hosted tick, so `Simulation` reads it as before.
  - A tick that faults counts, and the stream is updated after it, so the world stays whole; a paused runner's clock stands and `frame` returns 0. The fault is in a `OnceCell`, the first one winning.
  - `Runner::present` leaves the caller's frame alone on a fault: a module sends a whole frame, which replaces it, and only a linked game has it reset first. So "the last picture" is the one of a caller that keeps its frame, as the window does.
  - State is taken of hosted games only (a linked one has no reload, and its `save` may cost): after `init` and `restore`, then every `TickRate::hz` ticks, into a second buffer so that a failed take keeps the last. `Runner::save` does not update it. Only tests read it until step 7 (`Simulation::last_state` is `cfg(test)`).
  - The fixture's options are in its module docs. It writes at `(tick % 1024, 0, 0)`, so a benchmark fills 32 chunks at most. Tests and benchmark link it by `#[path]`, and build it through `crates/hive/tests/support/fixture.rs`: cargo from inside the test, in release, into the workspace's target directory as `cargo metadata` gives it.
  - What a built module cannot do (another ABI number, a missing import or export, bad bytes and addresses, a call outside a tick) is tested with modules in the text format. `hive-module` got a feature `wat` that `hive`'s dev-dependencies turn on, so wasmtime stays in one crate (ADR 0034).
  - The gate's `clippy-wasm` became a function that also names the fixture, and `headless` allows `hive-module`.
  - `sandbox-game` has no feature `module` yet: nothing builds it as a module before step 9. `run`, `benchmark` and `screenshot` still take a `Game`: step 8.
  - Benchmarks (development machine, release, `cargo bench -p hive --bench module`): a tick with 10 calls 0.53 µs linked and 2.16 µs hosted (+1.6 µs, budget 20 µs); a `present` with one cube 8 ns and 398 ns (+0.39 µs, budget 10 µs).

## 7. feat(hive): swap a game's module between ticks
- Status: done
- Changes: `Runner::reload`, blocks and textures by name in `Setup`, the registry replaced in the world, the streaming and `ChunkCache`; parameters by name; ARCHITECTURE.md where it says that the registry is frozen after `init`.
- Tests: the reload cases of "Done when"; a reload refused in `init`, in `restore` or for a texture leaves the old game as it was; one after a fault continues from the last state; an old default gives way to the new one and a moved slider does not; jobs under way during a reload arrive with the right blocks, and a mesh made with the old table is not kept; a block that was only added has its look.
- Decisions:
  - The names the world has cross as `hive_api::KnownNames` (blocks from id 1, textures from id 0), which `Setup::with_known` takes; `Setup::new` is it with none. They go in the request of `hive_init`, after the rate, since the module's own `Setup` must give the same ids. This changes an export's message without raising `wire::ABI`: no module of number 1 has been released, engine and game being of one branch. The ADR's rule applies from the merge on. Accepted by the owner.
  - `Declarations` stays in declaration order, its ids being `Setup`'s. `convert::registry` rebuilds the id order from the known names: those first, a block not declared again as solid magenta (the same properties a saved unknown block gets, now one constant), then the new ones. A block may name only textures declared in this `init`, not one the world keeps and the game dropped.
  - A texture no longer declared stays in `Simulation::textures` with its last definition, so ids stay positions in that list. Telling the client which ones were dropped (for magenta at another size) is step 8's, which adds what it reads from `Reload`.
  - The halves are `Runner::prepare_reload` and `commit_reload`, crate-only, around a `Reload` value, in `simulation/reload.rs`; the public call is `Runner::reload`. A `Reload` fits the world only until the next tick.
  - `ReloadError` is `Fault(GameFault)` or `Game(RestoreError)`: `GameFault` already names a module that cannot be instantiated and a refused declaration.
  - The state the new module gets is taken by the same call as the periodic one, so an old module that faults as it saves is paused and the last state stands, also when the reload is then refused. The new module's own state is taken before the swap, as at a start, so a `save` that fails refuses it.
  - The new module gets the options of the old one. A test changes them (`set_options`, `cfg(test)`) so that the one fixture module declares other things, which runs the module's own `Setup` with the known names; the fixture gained the options `textures`, `sounds` and `speed`, and `terrain` names a block.
  - Parameters are moved in `InputCollector::reload`. "Still has the old default" is bit for bit; the mouse motion and the voice are the player's and are kept, held and pending buttons are not.
  - `hive_world::World::replace_registry` panics unless every id keeps its name; `WorldState::reload` also gives the streaming the new registry for jobs submitted from then on. Jobs in flight keep the old one, which holds every name their edits can have.
  - `WorldState::registry_number` grows at every reload. `ChunkCache` compares tables with `BlockTable::draws_alike_in` and keeps its own `look` number, grown only when a known id draws differently, stored in each entry: a world built in place is rebuilt at once, a streamed one lists every chunk again (as on its first pass). A mesh result of an older registry number is dropped and its chunk rechecked, whether or not a look changed, as the Design says.
  - (From the review.) A streamed chunk that is not surrounded after a look change keeps its old mesh until its neighbours load: it cannot be meshed without them, and dropping the mesh would make it vanish. Stated in the module docs of `client/chunks/streamed.rs`; ADR 0036 draws the old meshes until the new ones are made.
  - Nothing is drawn differently until the window calls a reload (step 8), so no screenshot was taken and no reference image changed. Contract 6 and the entry points of ARCHITECTURE.md describe the swap.

## 8. feat(hive): open a window on a module and take new ones
- Status: done
- Changes: `run_module`, `ModuleUpdate`, the panel's group `game`, `Screenshot::game_status`, textures and sounds replaced on a reload; ARCHITECTURE.md.
- Tests: textures redrawn at another size with one removed, whose layer turns magenta; the updates' effect on the app's state without a window; the panel's line for each state; a hosted screenshot equals the linked one.
- Decisions:
  - `ModuleUpdate`, `GameStatus` and what follows the updates are in `client/modules.rs`. `Modules` touches no window (the renderer is an `Option`), so the tests drive it. The app stays generic over its game: `Hosting` holds the `Modules` and the identity function that shows its `Runner<P>` as a `Runner<ModuleGame>`; `start` and `launch` take a `Mode` (play, benchmark, hosted).
  - `GameStatus` is public, for `Screenshot::game_status`: `Running`, `Building`, `Reloaded`, `Failed(why)` and `Paused(why)`. The group shows one line, the last thing that happened: a fault becomes the status when first seen, and a build or swap after it takes its place, so a failed build of the fix shows while the game is still paused. A module refused while paused keeps its reason on screen.
  - A refused module also keeps its reason when the old one fails as its state is saved for it (from the milestone review): `Modules::take` calls `observe` on the runner's fault before it sets `Failed`, so the frame's `observe` finds that fault already seen. The log has both.
  - The group `game` is at the top of the panel, not under `Settings`, where the panel scrolls it out of sight (the panel already needs a taller picture for `audio`). A long compiler output wraps and pushes the rest down; trimming it is the launcher's (step 9).
  - While paused, the group `save` says `paused: nothing is being saved` in place of the last save's line (`SavePanel::paused`, not a new `SaveStatus`, which says how a save went).
  - Every update that arrived is followed in order, so two ready modules are two swaps. None is taken while the loop sleeps; they wait in the channel.
  - The log times each swap, from taking the module to the textures uploaded, and says how long after its `Building` it was. The time from saving a file is only known to the launcher, which logs its part in step 9. The mesh cache's own rebuild comes later in that frame and is not in the figure.
  - `Reload` gained what the client checks between the halves: the textures, the ids of those no longer declared, and the sounds. `textures::decode_reload` takes the new size from the first declared texture, or keeps the running array's if none is declared; a dropped texture keeps its picture if it has that size, else it is magenta. `TextureImage::side` was added to `hive-assets` for it.
  - Replaced clips are kept in `Audio` until no voice plays, then freed, so the mixer's thread frees none (`hive-audio`'s invariant); with no output they are freed at once.
  - `RunError::Module` and `ScreenshotError::Module` are new, a hosted game's refused declaration still being `Setup`. A module that fails in a tick or `present` of a screenshot is that error, since the picture would be black and pass for a result. A save opened with a module that fails is `Module`, not `Save`. `Program`'s `StartError` is now also `Into<GameFault>`, for these two.
  - `Module` is `Clone` and `Debug` (`hive-module`), for `ModuleUpdate`'s `Debug` and so that the tests send one compiled module many times.
  - The module fixture gained `name=hex` entries in `textures` and `sounds`, so the client can decode them, an empty `sounds` for none, and `camera`. The hosted screenshot has no terrain: what a tick can write in a streamed world depends on when its chunks arrive.
  - The sandbox changed only by `game_status: None` in its screenshot spec; `--hosted` and the scene `reload` are step 9's, so no reference image changed.

## 9. feat(sandbox): play the module and rebuild it on save
- Status: done
- Changes: the launcher's build, watch and options; `--hosted` for screenshots; the scene `reload`; `dist.sh` builds the module, puts it beside the program and searches it for paths too; README, CLAUDE.md (scenes), ARCHITECTURE.md.
- Tests: linked against hosted over 300 ticks; the watcher on a temporary directory (a save, a half-written file, a deleted one); the build of a module that does not compile gives cargo's errors.
- Decisions:
  - `rebuild.rs` holds the whole of where the module comes from: the build, the watcher thread, loading the file beside the program and the trimming; `main.rs` only chooses linked or hosted (`play`, by `HOSTS_MODULES`).
  - "Under `cargo run`" is `CARGO_MANIFEST_DIR` set at run time and a `../sandbox-game/Cargo.toml` from it, so another project's variable falls to the file beside the program. The target directory is the grandparent of the program, and the profile its parent's name (`debug` is `dev`). Cargo is `$CARGO`, the own cargo of the toolchain that ran the launcher, run in the game's directory so that the `.cargo/config` files of its workspace apply (from the review).
  - Cargo's stderr is passed on line by line, so a first build of some length shows progress, and kept for the panel. A first build that fails prints it and ends with a one-line error.
  - `sandbox-game` has `crate-type = ["cdylib", "rlib"]`, which the Design's `cargo build` needs; native builds make a small library nothing loads. The gate's `clippy-wasm` also checks the game with the feature.
  - The watcher leaves out names that start with `.` or end with `~` (editors' swap and backup files, which change as one types), and takes the look before the first build as built. The time of a save is the newest time of a file that changed; a deletion alone has none and counts from the look that saw it, as does a file renamed or copied in with a date more than a minute older than that look (from the review): a real save is seen within a look or a build.
  - The panel gets rustc's first error up to its blank line, at most 12 lines (about an error with its notes), and `(the terminal has the whole output)`.
  - The launcher writes its two times (to the build's start and to its end, from the save) to stderr: it has no logger, and `log` would be a new dependency of it. With the engine's swap and frame times they give the time to playing.
  - Step 8's swap time left out the meshes, so the window also logs the time of the whole frame that swapped (`Modules::take` now says whether it swapped): ticks, meshes and the wait to present included.
  - `--hosted` writes `<scene>-hosted.png`, so that both pictures stay to be compared, and goes right after the scene. The pictures are not byte-equal everywhere: `editing` differs in 32 of 921 600 pixels, on edges of faces, the module's `sin` and `atan2` not being the system's (`terrain` is equal). The test allows one pixel in a thousand. Accepted by the owner.
  - The scene `reload` passes a written-out cargo output through the same trimming as a real one.
  - The 300-tick test (`hosted_tests.rs`, in the launcher, which has the game and the engine) plays the window's terrain at view distance 4, loading every chunk before each next tick so that both runs see the same world, and compares the blocks within 9 of every place the camera was.
  - The tests build the real game in the test's profile; the failing build is a two-file crate named `sandbox-game` in a temporary directory. The same crate, a `cdylib`, drives `watch` through a failed build, a mended one and the receiver gone, and an empty module of 8 bytes stands for the file beside the program (from the review).
  - Measured on the development machine (Windows, RTX 3060, `cargo run`'s dev profile, terrain, four swaps and two more around a panic): the build started 0.31 to 0.48 s after the save and ended 1.38 to 1.68 s after it; the swap took 3.1 to 4.0 ms and its whole frame 9.6 to 15.7 ms (budgets 5 s and 50 ms). The release build of `dist.sh` watches nothing, so it has no such times.
  - CLAUDE.md's scenes (`reload`, `--hosted`) were written by the main session, with the owner's word.
  - From the owner's manual check: `examples/sandbox/Trunk.toml` has Trunk watch `../sandbox-game` as well as its own folder. By default it watches only the folder of `index.html`, so with the game moved (step 3) saving it no longer rebuilt the web build or reloaded the page, as it did before. The web build stays linked, so the reload starts the game again from its save; swapping in the open page is M12b.
