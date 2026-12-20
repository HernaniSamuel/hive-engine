# 0001. Build on wgpu, winit and glam, not on an existing engine

Status: Accepted
Date: 2026-12-19

## Context

HIVE must run natively (Windows, Linux, macOS) and in browsers, and must allow
aggressive optimization of every subsystem, including rendering techniques
specific to voxels (GPU voxel ray tracing, custom meshing, packed vertex
formats). A general-purpose engine decides the frame loop, data layout and
render pipeline for us.

## Decision

Write the engine from scratch on three libraries:

- **wgpu** for the GPU: one API over Vulkan, DirectX 12, Metal and WebGPU.
- **winit** for windows and input, on desktop and on a web canvas.
- **glam** for math: SIMD vectors and matrices, the ecosystem standard.

## Consequences

- We control the frame loop, memory layout and every render pass.
- We write what an engine would give us: asset loading, audio wiring, UI for
  debugging. Each comes as its own milestone.
- Shaders are written in WGSL, the language wgpu targets on every platform.
- wgpu releases often with breaking changes; upgrades are planned, not casual.

## Alternatives considered

- **Bevy:** fast to start, but its renderer and ECS scheduling would sit between
  us and the optimizations this project exists for.
- **ash (raw Vulkan):** most control, but no web support and far more code.
- **glow / WebGL only:** runs everywhere, but no compute shaders, which GPU
  voxel ray tracing needs.
- **miniquad:** small and portable, but targets old graphics APIs with no compute.
