# 0042. A mesh is one 8-byte record a face, read by the vertex shader

Status: Accepted
Date: 2026-12-27

Amends 0014.

## Context

A face of a chunk mesh (one rectangle, ADR 0039) takes 152 bytes: 4 vertices of
32 and 6 indices of 4. On the recorded flight the meshes take 41 MiB of the GPU's
memory and 59 MiB of the CPU's, more than the blocks. Most of it repeats: the
corners follow from the block, the size and the face, the indices are the same
pattern in every chunk, and color and texture are written four times.

ADR 0014 lets the format change, but fixes its shape: vertices and indices,
uploaded as they are.

A prototype drew the recorded flight in three packed formats (RTX 3060, Vulkan,
1080p, one run each; the picture of the scenes `terrain` and `wireframe` was the
same to the byte in all):

| | GPU, KiB | `gpu.scene`, ms | same, culling mesher |
|---|---|---|---|
| today | 41 709 | 0.1058 | 0.2021 (M14) |
| 8 bytes a face, in a storage buffer | 2 196 | 0.1047 | 0.1887 |
| 8 bytes a face, as an instance | 2 196 | 0.1111 | not measured |
| 4 bytes a vertex, shared indices | 4 391 | 0.1035 | 0.1911 |

## Decision

`ChunkMesh` is a list of `MeshQuad`, 8 bytes each, uploaded as they are into a
storage buffer a chunk. `mesh.wgsl` finds its record as `vertex_index / 4`, its
corner as `vertex_index % 4`, and computes the position. One index buffer, with
the pattern `0 1 2 0 2 3`, serves every chunk. Corners 0 to 3 are `(−,−) (+,−)
(+,+) (−,+)` along the face's `across` and `up`, as before: for a positive face
of axis `i` those are the axes `i + 1` and `i + 2`, cyclically, and for a
negative one the same two swapped. The record is two `u32`, bit 0 the lowest:

| word | bits | what |
|---|---|---|
| 0 | 0–4, 5–9, 10–14 | the block's x, y and z in the chunk |
| 0 | 15–17 | the face, `Face::index` |
| 0 | 18–22 | the size less 1 along axis `i + 1`, for either sign of the face |
| 0 | 23–27 | the size less 1 along axis `i + 2`, likewise |
| 0 | 28–31 | the texture's layer, high 4 bits |
| 1 | 0–7, 8–15, 16–23 | red, green and blue, encoded as sRGB, rounded to the nearest of 0–255 |
| 1 | 24–31 | the texture's layer, low 8 bits; 4095 is none |

Color and texture are in the record, not in a table beside it. The old format
goes: there is one, as ADR 0014 says.

## Consequences

- 19 times less memory for meshes, and less to upload. The frame on the
  development machine is as long as before; meshers write less and get faster.
- A block's color has 256 steps a channel and is clamped to 0–1. `BlockTable`
  does it for cubes and meshes alike.
- At most 4095 textures; the engine allows 256 today. All 64 bits are used: a
  tint by biome (ADR 0039) can take the color, anything more needs a new format.
- Only rectangles of whole blocks fit. Block models (stairs, plants) will need a
  format and a pipeline of their own.
- The vertex stage needs storage buffers. WebGPU guarantees them; an old OpenGL
  driver may not have them, and is not supported.
- Many chunks can later share one buffer (multi-draw indirect): a draw's base
  vertex, 4 times its first record, reaches the shader in `vertex_index`.
- The old format cannot be switched to live, an exception to the rule of phase 2:
  commits are compared instead.

## Alternatives considered

- **4 bytes a vertex:** as fast, twice the memory, and 11 bits left for the look,
  so color would need a table.
- **Records as instances:** no storage buffer, but slower, and the chunk's origin
  would lose `first_instance`, which picks it today.
- **A number into a table of looks:** exact colors and room for materials, but a
  new contract between `hive` and `hive-render`, and numbers that must hold
  across a reload while old meshes are drawn (ADR 0036).
- **No index buffer, six vertices a face:** one buffer less, but each face runs
  the vertex shader six times, not four.
- **Keeping both formats:** two mesh types, shaders and sets of pipelines to
  change together.
