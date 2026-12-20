# 0006. Debug UI with egui, drawn by our own painter

Status: Accepted
Date: 2026-12-20

## Context

From M1 on, every milestone shows its numbers and its knobs on a debug panel
(ROADMAP): timings, quality levels, sliders, debug views. ADR 0001 left the
debugging UI for us to provide. It must run on desktop and in the browser,
over whatever the renderer draws, and cost little.

egui is the immediate-mode UI of the Rust ecosystem: no retained widget
state to keep in sync, a CPU tessellator whose output is plain triangles and
texture updates, and `egui-winit` to turn winit events into its input. In
December 2026, `egui-winit` 0.38.1 uses winit 0.30.13, the version of M0, and
supports `wasm32` (checked by building it for both targets). `egui-wgpu`
0.38.1, the official GPU backend, depends on wgpu 30, while M0 settled on
wgpu 31. One wgpu device cannot serve two wgpu versions, and egui has
historically shipped each wgpu upgrade a few weeks after wgpu.

## Decision

The engine's debug UI is built with **egui**. Its triangles and textures are
drawn by **a painter of our own in `hive-render`**: one pipeline, one WGSL
shader adapted from `egui-wgpu`'s (MIT OR Apache-2.0, credited in the file),
egui's texture updates, and a scissor rectangle per clipped mesh, drawn last,
over the frame. egui designs its colors and its antialiasing for blending in
gamma space, so the painter draws through a **plain (non-sRGB) view** of the
frame's texture, with egui's textures as plain `Rgba8Unorm` and the math of
`egui-wgpu`'s gamma-framebuffer shader; the 3D frame keeps its sRGB view.
Where a plain view of the target is not available, the painter falls back to
`egui-wgpu`'s linear-framebuffer math and logs it once. `hive-render` depends on
`egui` alone, never on `egui-wgpu`, so a wgpu upgrade never waits for egui.
Input reaches egui through `egui-winit`, used by `hive`'s client.

The UI exists only in `hive` with the feature `client`. Games never see egui
types: what a game shows on the panel it declares as plain data through the
Game API (its parameters, ADR 0007), so the rules of ADR 0003 hold.

## Consequences

- wgpu and egui upgrade independently; the painter (about 400 lines and one
  shader) is ours to keep working across wgpu upgrades.
- egui's paint callbacks (custom GPU drawing inside a widget) are not
  supported; a debug view that needs one draws its own pass instead.
- Upgrading winit waits for an `egui-winit` built on the new winit.
- The web build grows by egui and its embedded fonts.
- A shipping game carries the panel until a build without it is planned.

## Alternatives considered

- **`egui-wgpu`:** no painter to write, but it means going back to wgpu 30
  now, and every later wgpu upgrade waits for an egui release.
- **Dear ImGui (`imgui-rs`):** mature, but a C++ library to build, which is
  hard on `wasm32-unknown-unknown`.
- **An HTML overlay on the web and something else on desktop:** two UIs to
  build and keep in step.
- **A UI of our own:** full control, but text layout and widgets are a
  project of their own, unrelated to a voxel engine.
