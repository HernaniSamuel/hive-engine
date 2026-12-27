# 0039. What varies across a merged face is not in the mesh

Status: Accepted
Date: 2026-12-27

Amends 0014 and 0023.

## Context

M14 merges neighbouring faces that look the same into one rectangle. A vertex
only carries values at a rectangle's corners, so anything that changes from
block to block inside it either stops faces from merging or lives elsewhere.
Phase 3 brings two such things: light (block light and skylight) and ambient
occlusion (AO). ADRs 0014 and 0023 assumed AO per vertex. The packed vertex
format, next in phase 2, must know whether to keep room for them.

Measured on 320×320 blocks of synthetic hills (293 160 visible faces): merging
by look alone gives 59 975 rectangles; merging only where the AO of the corners
is also equal gives 112 212. Light would split them further, and every change of
light would remesh its chunks.

## Decision

A chunk mesh carries only what is the same over a whole rectangle: its place,
its face, its color and its texture. Two faces merge when they are neighbours in
one plane, face the same way and look the same (equal color and equal texture on
that face), whatever their light.

What varies from block to block is **found by position**: the fragment shader
knows the chunk, the position in it and the face, so it can tell which block it
is on and which one is in front, and reads their light and occlusion from data
of their own on the GPU. Phase 3 decides the form of that data (a small 3D
texture a chunk, or the voxel structure of the world) in an ADR of its own.

## Consequences

- Rectangles stay as large as the blocks allow, with any lighting.
- A change of light uploads light, and remeshes nothing. The limit of 8 edited
  chunks a frame (ADR 0023) does not grow because of light.
- The packed vertex format keeps no bits for light or AO.
- `ChunkView` does not grow by the 20 diagonal chunks for AO, as ADR 0014
  expected: whoever builds the light data reads them.
- Each lit pixel costs reads of that data, several of them for smooth light,
  and the data takes GPU memory. Phase 3 measures both.
- Faces are drawn 1/32 of a pixel wider (ADR 0040), so a fragment can lie just
  outside its rectangle and find the block beside it. In the plane of the face
  that is a neighbour's light on a sliver nobody sees, but the lookup must clamp
  the position to the chunk, or it reads block −1 or 32.
- Until phase 3 nothing uses this: today's light depends on the face alone.
- Something that varies and must be in the mesh after all (a tint by biome) has
  one place to go: the comparison of looks. Faces that differ then do not merge.

## Alternatives considered

- **AO and light in the vertices, merging only equal ones:** the classic way and
  the simplest shader, but nearly twice the rectangles for AO alone, and a
  remesh for each change of light.
- **Deciding in phase 3:** the packed vertex format would be designed without
  knowing, and changed again.
