# Experiment: rivers from the mountains to the sea, with waterfalls

The prototype of M22b's planner (2027-01-02), on the sandbox's land of M23b: its five biomes and
its sea, without the villages. Throwaway code, not meant to be merged: it shows that the method
works and what it costs. The one of M22a's planner, on the land of M21, is the commit before it.

## Run

The branch is older than the sea, so take the directory into a checkout of `main` first:

```sh
git checkout exp/rivers -- experiments/rivers && cd experiments/rivers
cargo run --release -- check                            # the numbers below, for SEED
cargo run --release -- map map.png 800 450 500 1000     # x, z, half the width, pixels
cargo run --release -- view view.png 960 92 440 100 -12 # eye x y z, yaw, pitch in degrees
```

Variables, with their defaults: `SEED` 7, `SALT` 4 (another set of rivers in the same world),
`SPRING` 500 (flow from which a river shows), `FALL` 4 (least height of a waterfall), `AHEAD` 4
(samples looked ahead to gather one), `CLIMB` 100 (cost of a block up, 1000 being a step), `CAP` 32
(longest path, in steps), `POND` 6 (points that make a water the sea), `WARP` 45 (meander, blocks).

## Method

`region` plans a square of cells of 128 blocks, each with one point, drawn in its middle 64×64:

1. **The sea** is where at least `POND` neighbouring points are under water: less is a pond.
2. **The way** of every point to the sea is the cheapest, by Dijkstra from the sea inland, in whole
   numbers, ties by place. Each point is joined to its four neighbours and across one diagonal of
   each square, drawn, so that no two ways cross.
3. **The flow:** each point adds water, more where it is wet and high, and passes all of it on.
4. **The course** goes from the middle of one way to that of the next, a quadratic curve around the
   point between them, moved by noise, in 16 samples. All is rounded to 64ths of a block.
5. **The level** is a whole number: the lowest ground passed so far, less one, never under the sea.
   Curves that join reach the lowest of their ends before they come near each other.
6. **The descent:** where the level must fall before the next sample, it looks `AHEAD` samples
   on. If it falls by `FALL` or more by then, all of that is one waterfall, here, and what follows
   is a gorge. If not, it goes down in steps of one block. The cut, a *lip*, is straight across.

`Map::column` says what a block column becomes, from the pieces near it alone:

- **In the water** (`wet`), if it is within half a width of a piece and on that piece's side of the
  lips near it, or in the round pool under a fall. The lowest level counts.
- **The bed** of one in the water is under the level, and under that of any lower water beside it: so
  the last column before a fall is water from top to bottom, and the fall is a wall of water.
- **The ground** of one beside it is brought between two slopes that start at the water, on the
  piece's side of the lips, which makes the valley and the cliff around a fall.
- **The bank:** a dry column is at least as high as the water of the four beside it. This is last,
  so no bank is ever too low.

A path costs at most `CAP`, so nothing farther than twice that changes a region. A rule that left
out a river for what happens downstream broke this: 285 columns differed between two regions in one
of the 24 cases below, so there is none. A cost of climbing keeps the rivers out of deep cuts.

## Results

`check` over 16 seeds, 1 to 16, each 4096×4096 blocks, 1.4 million columns of river in all:

- No water without a bank, and no step of the water above one block but at a fall.
- 15 million columns from regions cut in other places: none unequal.
- At most 1456 of 16 384 chunk columns have a column that is moved. The ground is lowered by 137 at
  most, beside a river in a gorge, and raised by 20.
- A region of 4096 blocks: 20 to 30 ms of one thread, with eight at work (heights 11 to 16, paths 7
  to 11, rivers 2 to 7), at most 3500 pieces and 330 lips. A column: 0.5 µs with its ground.
- Half the width of a river: 3 at the median, 4.6 at the 90th percentile, 7.5 at most.

Eight more cases with `SPRING=250` and `FALL` 2 to 16: no water without a bank and no column unequal,
at most 7200 pieces and 1750 lips. With `FALL=16`, up to 272 of 267,000 columns have a step of the
water above one block that is no fall: a steep descent that is not gathered has no room for its
steps.
