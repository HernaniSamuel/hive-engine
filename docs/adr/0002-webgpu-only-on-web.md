# 0002. Require WebGPU on the web; no WebGL2 fallback

Status: Proposed
Date: 2026-12-19

## Context

wgpu can run in browsers through WebGPU or through WebGL2. WebGL2 has no
compute shaders and no storage buffers. The graphics roadmap (GPU voxel
structures, ray-traced shadows and GI, GPU culling, indirect drawing) is built
on compute shaders. Current Chrome, Edge, Firefox and Safari ship WebGPU.

## Decision

The web build targets WebGPU only. Browsers without it get a clear message
instead of a degraded renderer.

## Consequences

- One rendering path to write, test and optimize, on desktop and web alike.
- Compute shaders are available everywhere from day one.
- Old browsers and some older devices cannot run HIVE games.

## Alternatives considered

- **WebGL2 fallback:** reaches more devices, but every GPU feature needs a
  second, weaker implementation, and the gap grows with each graphics milestone.
