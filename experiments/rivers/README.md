# Experiment: rivers from the mountains to the sea

The prototype behind the entry M22b of the roadmap, written while M22a was planned
(2026-12-31), on the generator of M21. It is throwaway code: it shows that the method works
and what it costs, and is not meant to be merged.

## Run

```sh
cargo run --release -- map.png    # 8 km around the old start, with sea, beaches and rivers
cargo run --release -- check      # regions cut in other places agree; the water's banks
```

Arguments, in order, each optional: the picture's file (or `check`), seed (7), the middle's x
(-100) and z (80), half the width in blocks (4096), the picture's side in pixels (1000), size of
the seas (3000), offset of the sea's noise (0.1: more is more land), longest path (32), cost of
climbing a block (0.1), flow from which a river shows (8), lakes (0, or 1 for land under the
sea's level to stay so), meander in blocks (0). The pictures shown to the owner used:

```sh
cargo run --release -- full.png 7 -100 80 4096 1000 3000 0.1 32 0.05 5 1 45
cargo run --release -- near.png 7 -700 700 900 900 3000 0.1 32 0.05 5 1 45
```

## Method

`region` plans a square of cells of 128 blocks, each with one point, moved at random in it:

1. The height of each point, with the land pulled down to the sea near the shore.
2. The cheapest path from every point to the sea, by Dijkstra from the sea inland. A step costs
   at least 1, more at random and more where the water would climb. Each point is joined to its
   four neighbours and across one diagonal of each square, so that no two paths cross.
3. The flow: each point adds water, more where it is wet and high, and passes all of it on. A
   river is where the flow is above a threshold, and it is wider the more flows.
4. The course: curves through the points, moved by noise. The water's level is the lowest
   ground passed so far, so it never rises.

`Map::column` then holds each column near a river between two bounds around the water's level.

A path costs at most 32, so nothing farther than twice that many cells changes a region: one
computed with that margin finds the same rivers as any other.

## Results

- 1.25 million columns, from regions cut in different places: none unequal.
- A region of 4 km: some 33 ms of one thread (heights 11.5, paths 4.5, rivers 17), and 0.5 µs a
  column. Not optimized: it also keeps the parts of rivers outside the region until the end.
- 1 to 3 % of the river's blocks have a dry neighbour lower than the water, and some steps of
  the water are higher than one block. Both are to be solved in M22b.

The sea here is not that of M22a (ADR 0053), which has settings and seeds of its own, so the
coasts are in other places.
