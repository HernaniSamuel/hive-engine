# 0033. Game modules are plain WebAssembly that exchanges bytes with the engine

Status: Accepted
Date: 2026-12-25

## Context

ADR 0003 runs games as WebAssembly modules and leaves the interface, its
versions and the cost of a call to M12, web bridge first. The engine embeds a
runtime on native; in a browser it is a module itself, and JavaScript joins the
two. Browsers do not run WebAssembly components: `jco` translates them with a
Node step at every build, and calls its browser support experimental.

A prototype (development machine, release; the web in Node 22, whose V8 is
Chrome's), with 28 bytes in and 64 out per call:

| | wasmtime | web bridge |
|---|---|---|
| an empty tick, with 256 bytes of input | 0.1 µs | 0.6 µs |
| each call from the game to the engine | 0.07 µs | 0.3 µs |
| 32 768 blocks in one call | 45 µs | 37 to 54 µs |

## Decision

**A game module is a plain WebAssembly module with an ABI of our own**, defined
in `hive-api`. Requests and replies are bytes in the module's memory, encoded
field by field, little-endian, as saves are. There is one shape for each
direction:

- **Imports**, one per operation (`hive.raycast`, `hive.set_blocks`, ...):
  `(request, request_len, reply, reply_capacity) -> reply_len`, all `u32`. Each
  operation has a largest reply, and a smaller capacity is a fault, found before the
  operation runs, so nothing is ever cut short or done twice.
- **Exports**, one per entry point of `Game` (`hive_init`, `hive_tick`, ...):
  `(request_len) -> reply_len`. Request and reply share one buffer that the module
  owns. `hive_buffer(len) -> address` makes it hold at least `len` bytes, whose
  contents are then undefined; `hive_buffer(0)` only gives the address. The engine
  asks before writing a request and again before reading a reply, since the buffer
  may have moved, and an address is good until the module next runs.

`hive-api` holds both sides of the encoding, so games only see Rust types, and
the code that runs a module only sees bytes. The engine trusts nothing a module
sends. Bytes that do not decode (a wrong length or tag, text that is not UTF-8, an
address outside the memory) and a panic are a **fault** of the module (ADR 0036).
Bytes that decode to something the engine refuses, such as an unknown block, get the
error a linked game gets, and the game goes on; odd numbers in a frame are treated as
a linked game's are. The path of a texture's file (ADR 0016) does not cross, or a
module could have the engine read any file.

**One number is the ABI's version**, given by the export `hive_abi() -> u32`. The engine refuses a
module with another number. Adding an import leaves the number alone, since older
modules do not ask for it, and an engine too old for a module says which import
it lacks. Any other change raises it.

**The budget** is 100 calls a tick: about 10 µs on native and 35 µs on the web, of
a tick of 33 ms. What needs more gets a batch call. A frame costs one call.

## Consequences

- The web bridge, ADR 0003's largest risk, took about 50 lines in the prototype,
  with no new dependency, and the same module file runs on both.
- A hosted game's pictures reload with the module, not by watching their files.
- We write and test the encoding of every type. Tests run it natively, with no
  WebAssembly, by joining the two sides.
- Another language needs a library of its own over the same bytes.
- Until third parties ship modules, the engine supports only its current version,
  and game and engine are built together. Modding beyond M12 decides how long an
  old version stays supported.
- `sin`, `cos` and the like are compiled into the module, so a game's math gives
  the same bits on every platform, except for the payload of a NaN.
- **Larger worlds:** block positions cross as `i64`. Positions are `f32` as in ADR
  0010, and a chunk part changes the encoding and so the version.
- **Dimensions:** imports act on the world of the tick; a request can name another
  one in a later version.

## Alternatives considered

- **Component Model and WIT:** generated bindings for many languages, but no
  browser runs it, and each reload on the web would need `jco` in Node.
- **Raw structs in shared memory:** no encoding, but layouts, glam's included (ADR
  0010), become the contract.
- **serde with a binary format:** less code, but the bytes would follow our structs
  and a dependency's rules (as in ADR 0030).
- **One import with an operation number:** a missing operation shows only when it is
  called, not when the module is loaded.
