# 0016. Textures are declared by the game, as PNG bytes in its binary

Status: Accepted
Date: 2026-12-22

## Context

M5 gives blocks textures. The engine ships no content (ADR 0012), so the
pictures are the game's, and they must reach the engine on desktop, on the web
(no file system, ADR 0002) and from a WebAssembly module at M12 (plain data,
no references or callbacks, ADR 0003). The headless build of `hive` depends on
glam and `hive-world` only (ADR 0013), so it cannot decode pictures. Shaders
already set a pattern: embedded in the binary, with the source path beside
them, watched for hot reload on desktop.

The GPU reads block textures from one texture array, so that a chunk is one
draw call. Its layers all have one size, and WebGPU guarantees only 256 of
them (`maxTextureArrayLayers`).

## Decision

A game declares each texture in `Game::init` with
`Setup::texture(&TextureDef)`: a name (`namespace:name`, a kind of content with
its own names, the `hive` namespace reserved), the bytes of a PNG file, and,
optionally, the path the file came from. It gets a `TextureId`, which a
`BlockDef` names per face. The macro `hive::texture!(name, path)` builds the
definition with `include_bytes!`, so the picture is in the binary and nothing
is loaded at run time. The path is used only for hot reload on desktop, and a
missing file there is not an error.

`Setup` checks names and counts. The PNGs are decoded by `hive-assets` when the
client starts, before the window opens, and one that cannot be used stops the
program with an error naming it. A headless build keeps the bytes and never
looks at them. All textures of a game are square, opaque, of one power-of-two
size up to 256, and at most 256 in number, on every platform.

## Consequences

- The same code path on desktop and web, with no loading state and no file
  that can be missing.
- At M12 a module hands over its textures as bytes, like any other data, and
  a module reload brings its new pictures with it.
- Binaries grow by the size of the PNGs, a dedicated server's too, and a
  changed picture needs a rebuild outside hot reload.
- A player cannot replace textures by dropping files in a folder. Resource
  packs would be one more source of `TextureDef`s, decided when wanted.
- 256 textures is few for a large game. Most devices allow 2048 layers, but a
  game must run on all, so raising the limit (asking the adapter for more, or
  several arrays) needs a new ADR.
- A bad PNG is found when the client starts, not by a server or `init`.

## Alternatives considered

- **An asset folder read at run time (`fetch` on the web):** textures change
  without a rebuild and resource packs come for free, but it needs
  asynchronous loading, placeholder states and missing-file handling now, and
  a second channel beside the Game API at M12.
- **Raw RGBA pixels instead of PNG:** no decoder in the engine, but every game
  brings its own, and the bytes are many times larger.
- **A texture atlas instead of an array:** no layer limit and mixed sizes, but
  neighbouring pictures bleed into each other in the mip levels, and a quad
  cannot repeat its texture, which greedy meshing (phase 2) needs.
- **Decoding in `Setup::texture`:** errors come from `init`, but the headless
  build then carries a PNG decoder for pictures it never shows.
