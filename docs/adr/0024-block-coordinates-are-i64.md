# 0024. Block and chunk coordinates are `i64`

Status: Accepted
Date: 2026-12-23

## Context

`WorldPos` and `ChunkPos` hold `i32`, about 2.1 million km each way at 1 m a
block. The roadmap wants room for very large worlds, and M11 writes coordinates
to disk, after which changing them means migrating saves. Positions are `f32`
(ADR 0010) and shake long before either limit, so today no player reaches it.

In a prototype, 64 197 lookups in a `BTreeMap` of 9171 chunk positions took
2.1 ms with `i32` keys and 2.0 ms with `i64` (development machine, release).
WebGPU shaders have no `i64`; none takes a block coordinate as an integer.

## Decision

`WorldPos` and `ChunkPos` hold `i64`. Every `i64` is a valid block coordinate,
and a chunk's go from −2^58 to 2^58 − 1, the chunks that hold an `i64` block, so
conversions still cannot overflow. `WorldPos` converts from and to glam's
`I64Vec3` instead of `IVec3`. `CHUNK_SIZE`, `LocalPos` and offsets between
neighbours stay small integers.

- **Distances.** A squared distance between two chunks can overflow `i64`: code
  compares each axis first, or squares in `i128`.
- **Rendering.** `hive-render` identifies a chunk by its `[i64; 3]` origin and
  turns it into `f32` where it fills a buffer, as it did from `i32`.
- **Generation** gives the same blocks as before for every `i32` position. Noise
  is computed in `f64`, exact up to 2^53 blocks; beyond that terrain loses
  detail, the same way on every platform, and never panics.
- **On disk, on the network and at the module boundary** (M11, phase 4, M12) a
  block coordinate is an `i64`.

## Consequences

- The limit is 2^63 blocks each way, about 975 light years: no format has to
  change for size again.
- A `WorldPos` grows from 12 to 24 bytes, and so do batches of edits.
- What a player can reach is still set by `f32` positions: about 1 mm of
  precision at 16 km. ADR 0010's way out (draw relative to the camera, positions
  with a chunk part) stays open, and now has block coordinates to rest on.
- JavaScript sees an `i64` as a `BigInt`; M12's web bridge has to handle it.

## Alternatives considered

- **Staying with `i32`:** enough for any game planned, but it would be fixed in
  the save format at M11, for no measured gain.
- **`i64` across, `i32` up:** smaller, but the axes would have two types and the
  world an artificial limit on height again.
- **`i64` for chunks, `i32` for blocks:** a block of a far chunk would then have
  no coordinate.
