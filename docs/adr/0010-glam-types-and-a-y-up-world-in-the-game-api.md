# 0010. glam types and a right-handed, Y-up world in the Game API

Status: Accepted
Date: 2026-12-20

## Context

From M2 a game places a camera and objects in space, so the Game API needs
vector and rotation types and a convention for axes and units. ADR 0001
chose glam as the engine's math library, but until now `hive` without its
`client` feature depended on no crate at all, and the Game API used no math
types. Whatever types and axes the API uses now, every later system (chunks,
physics, meshing, rendering) and every game inherits; changing them later
touches all of them.

ADR 0003 requires plain data at the Game API, so that it can cross a
WebAssembly boundary at M12. glam's types are plain values, but their
memory layout is glam's choice (its SIMD backends, `Quat` and `Vec4` aligned
to 16 bytes unless its `scalar-math` feature is on) and may change between
its releases. ADR 0004 requires bit-identical world generation on native and
web.

## Decision

- `hive` depends on **glam** in every build, `client` or not, and re-exports
  it as `hive::math`. The Game API uses glam types (`Vec2`, `Vec3`, `Quat`)
  where it needs vectors and rotations; games use the same version through
  the re-export.
- **World space** is right-handed, **+Y up**; a camera with the identity
  rotation looks along **−Z**, with +X to its right. One unit is one block,
  one metre. Angles are radians.
- The renderer's projection is **reverse-Z** with an infinite far plane
  (depth 1 at the near plane, 0 at infinity), into a 32-bit float depth
  buffer: the precision stays even out to the horizon of a voxel world.
- Values cross the M12 boundary **by value, field by field**, never as raw
  memory of a glam type, so glam's layout never becomes part of the API
  (the same rule ADR 0004 sets for disk and network).
- Code that must give the same bits on every platform (world generation)
  uses glam only for component-wise operators (`+ − × ÷` on each lane, and
  per-lane `sqrt`), which IEEE 754 makes exact, and scalar `f32` or integer
  math otherwise. It does not use glam's composite operations (`dot`,
  `length`, `cross`, matrix and quaternion products): glam computes them
  with SIMD on x86_64 and aarch64 and with scalar code on `wasm32`, adding
  in a different order, so their bits differ by target. Nor anything built
  on `sin`, `cos`, `exp` or `powf`.
- Positions are `f32` world coordinates. Far from the origin their
  precision drops (about 1 mm at 16 km, 4 mm at 65 km); when a world gets
  that large, the renderer draws relative to the camera and positions gain
  a chunk part, through a later ADR that extends this one.

## Consequences

- Games and engine crates share one set of math types; no conversion at the
  API, no second math library in a game.
- The headless build of `hive` now depends on glam, a pure-Rust crate with
  no window or GPU; the `headless` gate still checks winit and wgpu only.
- glam upgrades (its 0.x releases break) change the Game API; they are
  planned, as wgpu upgrades are (ADR 0001).
- Y-up matches glam's and wgpu's conventions and the usual voxel-game
  layout (height on Y), so no axis swap sits between world and renderer.

## Alternatives considered

- **Plain arrays (`[f32; 3]`) in the API, glam inside the engine only:**
  keeps the headless build free of dependencies, but every game converts by
  hand or brings its own math library.
- **Our own math types in `hive`:** full control of layout, but a math
  library to write and test, which ADR 0001 decided against.
- **Z-up (as in CAD and some engines):** no advantage for voxels, and it
  disagrees with glam's and wgpu's defaults.
- **Standard depth (0 near, 1 far) with a far plane:** simpler to read, but
  the float precision is spent near the camera and distant terrain flickers.
