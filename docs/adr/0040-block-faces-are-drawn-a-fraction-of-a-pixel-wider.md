# 0040. Block faces are drawn a fraction of a pixel wider

Status: Accepted
Date: 2026-12-27

## Context

Merged faces meet in T-junctions: the corners of small rectangles lie in the
middle of a large one's edge. The GPU rounds each corner to a fraction of a
pixel, so such an edge and the corners on it do not land on exactly the same
line, and single pixels between them show what is behind: the sky through the
ground. They flicker as the camera moves.

Measured with M14's prototype against the culling mesh, whose faces share their
corners, over 150 views of synthetic hills (RTX 3060, Vulkan). A hole is a pixel
of sky where the culling mesh draws ground. On the fallback (software) adapter,
20 views at 320×180 gave 124 holes, and none at 1/32:

| Widened by | holes, 320×180 | 1280×720 | 2560×1440 | pixels that differ, 1280×720 |
|---|---|---|---|---|
| nothing | 810 | 2895 | 5870 | 0.006 % |
| 1/128 px | 1 | 17 | 37 | 0.05 % |
| 1/64 px | 3 | 4 | 9 | 0.11 % |
| 1/32 px | 0 | 2 | 0 | 0.21 % |

## Decision

`mesh.wgsl` moves each corner of a face outwards, along the two axes of the
face, by **1/32 of a pixel** at that corner's distance, so that neighbouring
rectangles overlap by a hair. The amount follows the distance, the field of view
and the target's height, which reach the shader in the camera uniform as the
size of a pixel at distance 1. A corner behind the camera is not moved. The
movement is added in clip space, after the corner's own transform, so that a
large world position does not round it away. The texture coordinate moves with
the corner, so texels stay in place, and the wireframe's lines are drawn 1/32 of
a pixel further in, so they stay too.

Every mesh is drawn this way, whichever mesher made it, and so are the instanced
cubes of `cube.wgsl`, which must look like the meshes. The mesh itself keeps its
whole-number positions.

## Consequences

- Next to no holes at the resolutions measured, near the origin and 10 km away, with no extra vertices and
  nothing for a mesher to know.
- Far out the holes return: 8 a view 100 km from the origin at 1280×720, and
  over a thousand 1000 km away, where `f32` positions shake by more than the
  widening. The way out is ADR 0010's, drawing relative to the camera, and
  belongs to the milestone that takes it.
- Not the same picture to the byte: in the sandbox's textured scenes about 0.5 %
  of the pixels differ by more than 8 levels of 255, at the borders of blocks
  and texels, from a shift of a fraction of a pixel. Cubes and unmerged
  meshes still agree with each other as before.
- Where two faces of one plane overlap, either may win, by the rounding of their
  depths. The draw order is fixed, so the same view gives the same picture.
- A pass that draws the meshes from elsewhere (the sun's shadows, a portal, a
  headset's second eye) gives the shader its own pixel size. Two passes that
  must agree on the depth use the same one.
- A shape whose edges must not grow (a block model with thin parts, later) needs
  a pipeline without it.
- The rare holes that remain are measured by a test, not promised away.

## Alternatives considered

- **Leaving the holes:** what many voxel games do, but the roadmap asks for the
  same picture, and 20 to 40 pixels a view flicker.
- **Splitting rectangles where a corner touches their edge:** no holes, but most
  of the gain in triangles goes with them, and a chunk's mesh would depend on
  how its neighbours were merged.
- **A fixed widening in blocks:** no uniform needed, but too much up close or too
  little far away.
- **1/64 of a pixel:** half the pixels differ, with a few more holes left.
