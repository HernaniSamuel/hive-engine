# 0014. Chunk meshes: `hive-mesh` owns the vertex format, `hive-render` draws it

Status: Accepted
Date: 2026-12-21

## Context

M4 creates `hive-mesh` (layer 2), which turns a chunk into "GPU-ready
geometry" (ARCHITECTURE.md, crate map), behind a `Mesher` trait so that
meshers can be swapped and measured side by side (naive and face-culling now;
binary greedy and a packed vertex format in phase 2). Until now
`hive-render` (layer 3) draws chunks as instanced cubes and knows nothing of
blocks: it depends on `hive-diagnostics` alone.

Two things are costly to change once meshers and the renderer exist:

- **Who defines the vertex.** The mesher writes vertices and the renderer's
  shader reads them, so the layout is one contract with two sides. Layer 2
  cannot depend on layer 3, so `hive-mesh` cannot use a type of
  `hive-render`. A naive mesh of a full chunk is about 25 MB of vertices.
- **What a mesher sees.** Hiding the faces between two chunks needs the
  neighbouring chunks. The sandbox has one chunk, but M6 has many, and
  changing the trait then means changing every mesher, its tests and the
  benchmark.

## Decision

`hive-mesh` defines the mesh: `ChunkMesh` (a `Vec<MeshVertex>` and a
`Vec<u32>` of triangle indices) and `MeshVertex`, a `#[repr(C)]`, `Pod`
struct whose layout is the vertex buffer's. `hive-render` depends on
`hive-mesh` (layer 3 on layer 2, which the dependency rule allows) and
uploads a `ChunkMesh`'s slices as they are, with no copy or conversion; its
mesh shader is written against `MeshVertex`. A change of vertex format
changes `hive-mesh` and that shader, and nothing between them.

A mesher reads a `ChunkView`: the chunk and its six face neighbours (each
`Option<&Chunk>`, a missing one reads as air), from `hive-world`'s
read-only types (contract 1), and a `BlockTable` of what meshing needs
about each block (whether it is opaque, its color), built once from the
frozen registry by the caller, not per chunk. The trait is

```rust
pub trait Mesher: Send + Sync {
    fn name(&self) -> &'static str;
    fn mesh(&self, view: &ChunkView<'_>, out: &mut ChunkMesh);
}
```

`mesh` clears `out` and fills it, so the caller reuses allocations and a
benchmark measures meshing, not the allocator. `&self` and `Send + Sync` let
a mesher be called from any thread. Whoever caches meshes remeshes a chunk
when its version or one of its neighbours' versions changes (ADR 0013).

## Consequences

- One vertex type, no conversion: a remesh costs the mesher and the upload.
- `hive-render` now sees `hive-world`'s types through `hive-mesh`; its "does
  not know what a block is" becomes "draws the geometry `hive-mesh` makes".
  It still never reads chunks or the registry itself.
- `hive-mesh` must stay free of anything the renderer cannot use on the web:
  it is plain data, `bytemuck` and the metric names of `hive-diagnostics`.
- The trait does not change when the world has many chunks (M6). When
  meshing moves to jobs (M7), the `Mesher` signature may stay, but
  `ChunkView::new` borrows the whole `World`, which a job that outlives the
  tick cannot hold: how a view is built for a job (a snapshot of seven
  chunks, or shared chunks) is M7's decision.
- Corners and edges of the neighbourhood (the 20 diagonal chunks) are not
  in the view: per-vertex ambient occlusion (phase 3) will widen
  `ChunkView`, by a new ADR.
- A cache that watches neighbours does six more version lookups per chunk per
  frame; M7 decides if that needs a cheaper path.

## Alternatives considered

- **`hive-render` defines its own vertex and `hive` converts each mesh:** the
  renderer stays blind to blocks, but every remesh copies (25 MB for a naive
  full chunk), and a format change touches three crates.
- **A shared lower crate for the vertex type:** a crate for one struct, and
  the mesher's output would still be shaped by the renderer.
- **A `ChunkView` of one chunk, neighbours from M6:** simpler now, but the
  trait, every mesher, the tests and the benchmark change at M6.
